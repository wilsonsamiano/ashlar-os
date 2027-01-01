//! Settings → Sound: where it is played, how loud, the equalizer, the microphone, and each app by itself

use crate::app::{Pick, button, group, line, line_above, note, switch, text, title};
use crate::gtk::{self, Object, app::Pen};
use crate::pages::{self, when_moved};
use ashlar_native::device;
use ashlar_native::settings;
use ashlar_native::sound::{self, BANDS, Device, Equalizer, Kind, Level, MOST, PRESETS, Player, Voice};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Everything the page shows that can also change somewhere else
#[derive(Clone, Default, PartialEq)]
struct State {
    outputs: Vec<Device>,
    inputs: Vec<Device>,
    speaker: Option<Level>,
    microphone: Option<Level>,
    players: Vec<Player>,
}

impl State {
    fn read() -> State {
        State {
            outputs: sound::devices(Kind::Output),
            inputs: sound::devices(Kind::Input),
            speaker: sound::level_of(Kind::Output),
            microphone: sound::level_of(Kind::Input),
            players: sound::players(),
        }
    }
}

/// Reads it at first and after every change, until the page is gone.
fn watch(updates: gtk::Line<State>) {
    loop {
        updates.send(State::read());
        let Some((mut program, output)) = sound::subscribe() else { return };
        let (tell, changes) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                // Programs that only ask for something, like this one, are "client" and would never end.
                if !line.contains(" on client") && tell.send(()).is_err() {
                    break;
                }
            }
        });
        while changes.recv().is_ok() {
            // One change comes in many lines.
            std::thread::sleep(Duration::from_millis(120));
            while changes.try_recv().is_ok() {}
            updates.send(State::read());
        }
        let _ = program.kill();
        let _ = program.wait();
        std::thread::sleep(Duration::from_secs(1)); // the sound service starts again
    }
}

/// A slider that also shows what others change, but not while a finger is on it
struct Slider {
    scale: Object,
    quiet: Cell<bool>,
    moved: Cell<Option<Instant>>,
}

impl Slider {
    fn new(scale: Object, call: impl Fn(f64) + 'static) -> Rc<Slider> {
        let slider = Rc::new(Slider { scale, quiet: Cell::new(false), moved: Cell::new(None) });
        let me = Rc::downgrade(&slider);
        slider.scale.on("value-changed", move |_| {
            if let Some(slider) = me.upgrade().filter(|slider| !slider.quiet.get()) {
                slider.moved.set(Some(Instant::now()));
            }
            true
        });
        let me = Rc::downgrade(&slider);
        when_moved(&slider.scale, move |value| {
            // Only what the user moved
            if me.upgrade().is_some_and(|slider| slider.is_held()) {
                call(value as f64);
            }
        });
        slider
    }

    fn is_held(&self) -> bool {
        self.moved.get().is_some_and(|moved| moved.elapsed() < Duration::from_millis(800))
    }

    fn show(&self, value: f64) {
        if !self.is_held() {
            self.quiet.set(true);
            self.scale.set_slider(value);
            self.quiet.set(false);
        }
    }
}

/// Runs it on another thread: the sound service may need a moment.
fn aside(work: impl FnOnce() + Send + 'static) {
    std::thread::spawn(work);
}

struct Page {
    me: Weak<Page>,
    shown: RefCell<State>,
    outputs: Object,
    inputs: Object,
    volume: Rc<Slider>,
    volume_text: Object,
    balance: Rc<Slider>,
    balance_text: Object,
    muted: Object,
    microphone: Rc<Slider>,
    microphone_text: Object,
    microphone_on: Object,
    players: Object,
    /// The sliders of the apps, in the order of `shown.players`
    player_sliders: RefCell<Vec<Rc<Slider>>>,
    /// While the page itself turns a switch
    quiet: Cell<bool>,
}

fn side(balance: f64) -> String {
    match balance.round() as i64 {
        0 => "The same on both sides".into(),
        more @ 1.. => format!("Right side, {more} % less on the left"),
        more => format!("Left side, {} % less on the right", -more),
    }
}

pub fn page() -> Object {
    let page = Rc::new_cyclic(|me: &Weak<Page>| {
        let balance_of = {
            let me = me.clone();
            move || me.upgrade().map_or(0.0, |page| page.balance.scale.slider_value().round())
        };
        let volume_of = {
            let me = me.clone();
            move || me.upgrade().map_or(0.0, |page| page.volume.scale.slider_value())
        };
        let turned = |act: fn(bool)| {
            let me = me.clone();
            move |on| {
                if me.upgrade().is_some_and(|page| !page.quiet.get()) {
                    aside(move || act(on));
                }
            }
        };
        Page {
            me: me.clone(),
            shown: RefCell::default(),
            outputs: gtk::row(0),
            inputs: gtk::row(0),
            volume: Slider::new(gtk::slider(0.0, 100.0, 5.0, 50.0), move |percent| {
                let balance = balance_of();
                aside(move || {
                    sound::mute(Kind::Output, false);
                    sound::set_level(Kind::Output, percent, balance);
                });
            }),
            volume_text: note(""),
            balance: Slider::new(gtk::slider(-100.0, 100.0, 5.0, 0.0), move |balance| {
                let percent = volume_of();
                // The middle is hard to hit with a finger.
                let balance = if balance.abs() < 6.0 { 0.0 } else { balance };
                aside(move || sound::set_level(Kind::Output, percent, balance));
            }),
            balance_text: note(""),
            muted: switch(false, turned(|on| sound::mute(Kind::Output, on))),
            microphone: Slider::new(gtk::slider(0.0, 100.0, 5.0, 30.0), |percent| aside(move || sound::set_level(Kind::Input, percent, 0.0))),
            microphone_text: note(""),
            microphone_on: switch(true, turned(|on| sound::mute(Kind::Input, !on))),
            players: gtk::column(0).class("group"),
            player_sliders: RefCell::default(),
            quiet: Cell::new(false),
        }
    });

    let widget = pages::page()
        .with(&title("Play"))
        .with(&group(&[
            &line("Play on", "", &page.outputs),
            &line_above("Volume", &page.volume_text, &page.volume.scale),
            &line("Mute", "The volume stays as it is", &page.muted),
            &line_above("Balance", &page.balance_text, &page.balance.scale),
        ]));
    let widget = if device::Device::this().is_surface() {
        let about = "Warmer bass and clearer voices, tuned for the speakers of the Surface Go 2";
        widget.with(&group(&[&line("Studio sound", about, &pages::studio_sound())]))
    } else {
        widget
    };
    let widget = Tuning::add_to(widget)
        .with(&title("Microphone"))
        .with(&group(&[
            &line("Record with", "", &page.inputs),
            &line("Microphone on", "Off: no app can hear anything", &page.microphone_on),
            &line_above("How loud", &page.microphone_text, &page.microphone.scale),
            &meter(),
            &voice_switch("Clear voice", "Takes away noise and the echo of the speakers, for every app", |voice| &mut voice.clear),
            &voice_switch("Even volume", "Makes a quiet voice louder and a loud one quieter", |voice| &mut voice.even),
        ]))
        .with(&title("Apps"))
        .with(&page.players);

    let me = page.me.clone();
    let updates = gtk::line(move |state| me.upgrade().inspect(|page| page.show(state)).is_some());
    if let Ok(updates) = updates {
        std::thread::spawn(move || watch(updates));
    }
    page.show_players(&[]);
    // The page needs it for as long as it is there, which is until Settings is closed.
    std::mem::forget(page);
    widget
}

impl Page {
    fn show(&self, state: State) {
        let before = self.shown.replace(state.clone());
        if before.outputs != state.outputs {
            self.list(&self.outputs, Kind::Output, &state.outputs);
        }
        if before.inputs != state.inputs {
            self.list(&self.inputs, Kind::Input, &state.inputs);
        }
        self.quiet.set(true);
        if let Some(now) = state.speaker {
            self.volume.show(now.percent);
            // Without any volume nobody knows the balance.
            if now.percent > 0.0 {
                self.balance.show(now.balance);
                self.balance_text.set_text(&side(now.balance));
            }
            self.volume_text.set_text(&format!("{} %", now.percent.round()));
            self.muted.switch_to(now.muted);
        }
        self.microphone.scale.enable(state.microphone.is_some());
        self.microphone_on.enable(state.microphone.is_some());
        match state.microphone {
            Some(now) => {
                self.microphone.show(now.percent);
                self.microphone_text.set_text(&format!("{} %. Quiet voices need more, but then it also hears more of the room.", now.percent.round()));
                self.microphone_on.switch_to(!now.muted);
            }
            None => self.microphone_text.set_text("No microphone is connected"),
        }
        self.quiet.set(false);
        let names = |players: &[Player]| players.iter().map(|one| (one.index.clone(), one.name.clone(), one.level.muted)).collect::<Vec<_>>();
        if names(&before.players) != names(&state.players) {
            self.show_players(&state.players);
        }
        for (slider, player) in self.player_sliders.borrow().iter().zip(&state.players) {
            slider.show(player.level.percent);
        }
    }

    fn list(&self, place: &Object, kind: Kind, devices: &[Device]) {
        place.empty_box();
        if devices.is_empty() {
            place.clone().with(&note("Nothing is connected"));
            return;
        }
        let names: Vec<String> = devices.iter().map(|device| device.label.clone()).collect();
        let used = devices.iter().position(|device| device.used);
        let list = gtk::choice(&names, used.unwrap_or(0));
        if used.is_none() {
            list.choose(None);
        }
        let (devices, chosen) = (devices.to_vec(), list.clone());
        list.on("notify::selected", move |_| {
            if let Some(device) = devices.get(chosen.chosen()).filter(|device| !device.used).cloned() {
                aside(move || {
                    sound::choose(kind, &device);
                });
            }
            true
        });
        place.clone().with(&list);
    }

    fn show_players(&self, players: &[Player]) {
        self.players.empty_box();
        self.player_sliders.borrow_mut().clear();
        if players.is_empty() {
            self.players.clone().with(&line("Nothing is playing", "Apps that play something are here, each with its own volume.", &gtk::row(0)));
        }
        for player in players {
            let index = player.index.clone();
            let slider = Slider::new(gtk::slider(0.0, 100.0, 5.0, player.level.percent), move |percent| {
                let index = index.clone();
                aside(move || sound::set_player(&index, percent));
            });
            let index = player.index.clone();
            let on = switch(!player.level.muted, move |on| {
                let index = index.clone();
                aside(move || sound::mute_player(&index, !on));
            });
            let top = gtk::row(14).with(&text(&player.name).class("line-name").hexpand()).with(&on.valign(gtk::Align::Center));
            self.players.clone().with(&gtk::column(4).class("line").with(&top).with(&slider.scale));
            self.player_sliders.borrow_mut().push(slider);
        }
    }
}

fn voice_switch(name: &str, about: &str, part: fn(&mut Voice) -> &mut bool) -> Object {
    let turned = switch(*part(&mut Voice::load()), move |on| {
        let mut voice = Voice::load();
        *part(&mut voice) = on;
        voice.save();
        aside(move || {
            voice.apply();
        });
    });
    line(name, about, &turned)
}

/// How long the level is measured after the switch was turned on. Nobody should be listened to because they forgot it.
const MEASURE_FOR: Duration = Duration::from_secs(120);

fn meter() -> Object {
    let (bar, words) = (gtk::meter(), note("Shows how loud you are. Nothing is saved."));
    let running = Arc::new(AtomicU32::new(0));
    let (shown, said) = (bar.clone(), words.clone());
    let on_off: Rc<RefCell<Option<Object>>> = Rc::default();
    let itself = on_off.clone();
    let turned = switch(false, move |on| {
        // Every turn of the switch ends what was started before.
        let turn = running.fetch_add(1, Ordering::Relaxed) + 1;
        if !on {
            shown.set_meter(0.0);
            said.set_text("Shows how loud you are. Nothing is saved.");
            return;
        }
        let (bar, words, turned, now) = (shown.clone(), said.clone(), itself.clone(), running.clone());
        let most = Cell::new(0.0_f64);
        let updates = gtk::line(move |level: Option<f64>| {
            if now.load(Ordering::Relaxed) != turn {
                return false;
            }
            let Some(level) = level else {
                if let Some(turned) = turned.borrow().as_ref() {
                    turned.switch_to(false);
                }
                return false;
            };
            // It falls slowly, as the eye cannot follow a voice.
            most.set(level.max(most.get() * 0.9));
            let decibels = 20.0 * most.get().max(0.001).log10();
            bar.set_meter((decibels + 60.0) / 60.0);
            words.set_text(&format!("{decibels:.0} dB. {}", judged(decibels)));
            true
        });
        let Ok(updates) = updates else { return };
        let running = running.clone();
        std::thread::spawn(move || {
            let began = Instant::now();
            sound::measure(|level| {
                updates.send(Some(level));
                running.load(Ordering::Relaxed) == turn && began.elapsed() < MEASURE_FOR
            });
            updates.send(None);
        });
    });
    on_off.replace(Some(turned.clone()));
    let top = gtk::row(14).with(&gtk::column(2).hexpand().with(&text("Test it").class("line-name")).with(&words)).with(&turned.valign(gtk::Align::Center));
    gtk::column(8).class("line").with(&top).with(&bar)
}

fn judged(decibels: f64) -> &'static str {
    match decibels {
        -3.0.. => "Too loud: it crackles.",
        -24.0.. => "Good for speaking.",
        -45.0.. => "A little quiet.",
        _ => "Hardly anything to hear.",
    }
}

// ---- Equalizer

struct Tuning {
    now: Cell<Equalizer>,
    tones: Vec<(Rc<Slider>, Object)>,
    bands: Vec<(Rc<Slider>, Object)>,
    curve: Object,
    preset: RefCell<Option<Rc<Pick>>>,
}

const TONES: [(&str, &str); 3] =
    [("Lows", "Drums and bass"), ("Mids", "Voices and most instruments"), ("Highs", "Cymbals, and how clear it sounds")];
/// In the list when the bands are like none of the presets
const OWN: &str = "own";

fn decibels(gain: f64) -> String {
    if gain == 0.0 { "0 dB".into() } else { format!("{gain:+} dB") }
}

fn frequency(of: f64) -> String {
    if of >= 1000.0 { format!("{}k", of / 1000.0) } else { format!("{of}") }
}

impl Tuning {
    fn add_to(page: Object) -> Object {
        let now = Equalizer::load();
        let tuning = Rc::new_cyclic(|me: &Weak<Tuning>| {
            let moved = |place: fn(&mut Equalizer, usize, f64), i: usize| {
                let me = me.clone();
                move |gain| {
                    if let Some(tuning) = me.upgrade() {
                        let mut now = tuning.now.get();
                        place(&mut now, i, gain);
                        tuning.set(now);
                    }
                }
            };
            let tones = (0..3).map(|i| {
                let scale = gtk::slider(-MOST, MOST, 1.0, now.tones[i]);
                (Slider::new(scale, moved(|now, i, gain| now.tones[i] = gain, i)), gtk::label("").class("dim-label"))
            });
            let bands = (0..BANDS.len()).map(|i| {
                let scale = gtk::upright_slider(-MOST, MOST, 1.0, now.bands[i]).size(-1, 150);
                (Slider::new(scale, moved(|now, i, gain| now.bands[i] = gain, i)), gtk::label("").class("dim-label").class("eq-text"))
            });
            let drawn = me.clone();
            Tuning {
                now: Cell::new(now),
                tones: tones.collect(),
                bands: bands.collect(),
                curve: gtk::app::drawing(move |pen, width, height| {
                    if let Some(tuning) = drawn.upgrade() {
                        draw(pen, width, height, &tuning.now.get());
                    }
                })
                .size(-1, 120),
                preset: RefCell::default(),
            }
        });

        let me = Rc::downgrade(&tuning);
        let on = switch(now.on, move |on| {
            if let Some(tuning) = me.upgrade() {
                tuning.now.set(Equalizer { on, ..tuning.now.get() });
                tuning.curve.redraw();
            }
            settings::save("equalizer", on);
            aside(move || {
                sound::start_equalizer(on);
            });
        });
        let presets: Vec<_> = PRESETS.iter().map(|(id, name, _)| (*id, *name)).chain([(OWN, "Your own")]).collect();
        let me = Rc::downgrade(&tuning);
        let turn_on = on.clone();
        let preset = Pick::new(&presets, now.preset().unwrap_or(OWN), move |id| {
            let bands = PRESETS.iter().find(|(preset, ..)| *preset == id).map(|(.., bands)| *bands);
            if let (Some(tuning), Some(bands)) = (me.upgrade(), bands) {
                tuning.set(Equalizer { bands, ..tuning.now.get() });
                // Who chooses one wants to hear it.
                turn_on.switch_to(true);
            }
        });
        tuning.preset.replace(Some(preset.clone()));

        let columns = tuning.bands.iter().zip(BANDS).fold(gtk::row(0).even(), |row, ((slider, gain), band)| {
            let name = gtk::label(&frequency(band)).class("dim-label").class("eq-text");
            row.with(&gtk::column(4).hexpand().with(gain).with(&slider.scale).with(&name))
        });
        let bands = gtk::column(8).class("line").with(&text("Ten bands").class("line-name")).with(&note("From the lowest to the highest tones, in Hz")).with(&columns);
        let me = Rc::downgrade(&tuning);
        let flat = button("Reset", move || {
            if let Some(tuning) = me.upgrade() {
                tuning.set(Equalizer { on: tuning.now.get().on, ..Default::default() });
            }
        });
        let tones: Vec<Object> = tuning.tones.iter().zip(TONES).map(|((slider, gain), (name, about))| {
            let top = gtk::row(14).with(&gtk::column(2).hexpand().with(&text(name).class("line-name")).with(&note(about))).with(gain);
            gtk::column(4).class("line").with(&top).with(&slider.scale)
        }).collect();
        tuning.show();
        let page = page.with(&title("Equalizer")).with(&group(&[
            &line("Equalizer", "For everything you hear, on every speaker and headphone", &on),
            &line("Sound", "", &preset.list),
            &gtk::column(0).class("line").with(&tuning.curve),
            &tones[0],
            &tones[1],
            &tones[2],
            &bands,
            &line("Start over", "Every tone back to the middle", &flat),
        ]));
        std::mem::forget(tuning); // for as long as Settings is open
        page
    }

    fn set(&self, now: Equalizer) {
        self.now.set(now);
        self.show();
        now.save();
        // What is saved by then, so that of two threads the last one is never the older one.
        aside(|| {
            Equalizer::load().apply();
        });
    }

    fn show(&self) {
        let now = self.now.get();
        for ((slider, words), gain) in self.tones.iter().zip(now.tones).chain(self.bands.iter().zip(now.bands)) {
            slider.show(gain);
            words.set_text(&decibels(gain));
        }
        if let Some(preset) = self.preset.borrow().as_ref() {
            preset.mark(now.preset().unwrap_or(OWN));
        }
        self.curve.redraw();
    }
}

/// How much louder or quieter every tone gets
fn draw(pen: &Pen, width: f64, height: f64, now: &Equalizer) {
    let ink = |alpha: f64| if settings::is_night() { [0.90, 0.94, 0.98, alpha] } else { [0.08, 0.14, 0.20, alpha] };
    let y_of = |gain: f64| height / 2.0 - gain.clamp(-15.0, 15.0) / 15.0 * (height / 2.0 - 4.0);
    for gain in [-12.0, -6.0, 0.0, 6.0, 12.0] {
        pen.color(ink(if gain == 0.0 { 0.45 } else { 0.12 }));
        pen.line(&[(0.0, y_of(gain)), (width, y_of(gain))], 1.0);
    }
    let points: Vec<_> = (0..=160)
        .map(|step| {
            let part = f64::from(step) / 160.0;
            (part * width, y_of(now.at(20.0 * 1000f64.powf(part))))
        })
        .collect();
    pen.color(ink(if now.on { 0.95 } else { 0.35 }));
    pen.line(&points, 2.5);
}
