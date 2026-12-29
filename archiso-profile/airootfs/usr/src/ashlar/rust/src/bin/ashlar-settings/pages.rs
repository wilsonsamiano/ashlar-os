//! The pages of Settings, except for the updates and the changes made on this tablet

use crate::app::{self, Choices, button, main_button, note, text, title};
use crate::gtk::{self, Align, Object, app as window};
use crate::wifi::WifiPanel;
use crate::{changes, updates};
use ashlar_native::settings::{self, capital};
use ashlar_native::approve::{self, Safe};
use ashlar_native::{clock, disk, json::Json, output, power, runtime_dir, spawn, spawn_shell, theme, volume};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const SUPPORT: &str = "https://buymeacoffee.com/wilsonsamiano";
/// Written by `faceunlock enroll`
const FACE_FILE: &str = "/etc/keyboardpop/face/ashlar.npy";

fn page() -> Object {
    gtk::column(12).class("settings-content").margins(18, 18, 22)
}

/// Runs a command in a terminal, which stays until a key is pressed.
fn in_terminal(command: &str) {
    spawn(&["foot", "-e", "/bin/bash", "-lc", &format!("{command}; echo; read -n1 -r -p 'Press any key to close...'")]);
}

/// Calls the function once the finger rests on a slider, so that not every step on the way is a program that runs.
fn when_moved(slider: &Object, call: impl Fn(i64) + 'static) {
    let (call, planned) = (Rc::new(call), Rc::new(Cell::new(false)));
    let moved = slider.clone();
    slider.on("value-changed", move |_| {
        if !planned.replace(true) {
            let (call, planned, slider) = (call.clone(), planned.clone(), moved.clone());
            gtk::once_after(60, move || {
                planned.set(false);
                call(slider.slider_value().round() as i64);
            });
        }
        true
    });
}

// ---- Appearance

/// The theme that is chosen, and everything on the page that shows it
struct Look {
    theme: RefCell<String>,
    night: Cell<bool>,
    status: Object,
    themes: Vec<(String, Object)>,
    custom: Object,
    modes: [Object; 2],
}

/// Counts the choices: only the newest one is carried out.
static NEWEST: AtomicU64 = AtomicU64::new(0);
static APPLYING: Mutex<()> = Mutex::new(());

impl Look {
    fn mode(&self) -> &'static str {
        if self.night.get() { "night" } else { "day" }
    }

    fn name(&self) -> String {
        format!("{} · {} Mode", capital(&self.theme.borrow()), capital(self.mode()))
    }

    fn mark(&self) {
        for (id, button) in &self.themes {
            button.set_class("suggested-action", *id == *self.theme.borrow());
        }
        self.custom.set_class("suggested-action", *self.theme.borrow() == "custom");
        self.modes[0].set_class("suggested-action", !self.night.get());
        self.modes[1].set_class("suggested-action", self.night.get());
    }

    fn apply(self: &Rc<Self>, theme: &str, color: Option<String>, night: bool) {
        self.theme.replace(theme.into());
        self.night.set(night);
        self.mark();
        self.status.set_text(&format!("Applying {}…", self.name()));
        let number = NEWEST.fetch_add(1, Ordering::SeqCst) + 1;
        let color = color.unwrap_or_else(|| settings::load().text("custom_hex").to_string());
        let words: [String; 3] = match theme {
            "custom" => ["custom".into(), if color.is_empty() { "#0d9488".into() } else { color }, self.mode().into()],
            _ => ["apply".into(), theme.into(), self.mode().into()],
        };
        let work = move || {
            let _one = APPLYING.lock();
            let current = || NEWEST.load(Ordering::SeqCst) == number;
            current().then(|| Command::new("/usr/local/bin/ashlar-theme").args(words).status().is_ok_and(|status| status.success()))
        };
        let look = self.clone();
        gtk::in_background(work, move |worked| {
            if NEWEST.load(Ordering::SeqCst) == number && let Some(worked) = worked {
                look.status.set_text(&if worked { format!("Active: {}", look.name()) } else { "Could not apply that theme.".into() });
            }
        });
    }
}

pub fn look() -> Object {
    let saved = settings::load();
    let or = |key: &str, otherwise: &str| [saved.text(key), otherwise].into_iter().find(|text| !text.is_empty()).unwrap_or_default().to_string();
    let (chosen, color) = (or("theme", "crystal"), or("custom_hex", "#0d9488"));
    let dot = |id: &str| gtk::column(0).class("theme-dot").class(&format!("dot-{id}")).size(12, 12).centered();
    let themes = theme::themes().into_iter().map(|theme| {
        let inside = gtk::row(8).centered().with(&dot(&theme.id)).with(&gtk::label(&theme.name));
        (theme.id, gtk::button_with(&inside))
    });
    let look = Rc::new(Look {
        theme: RefCell::new(chosen.clone()),
        night: Cell::new(saved.text("color_mode") == "night"),
        status: note(""),
        themes: themes.collect(),
        custom: gtk::button("Apply Color"),
        modes: ["☀ Day Mode", "🌙 Night Mode"].map(|text| gtk::button(text).hexpand()),
    });
    look.mark();
    let of_color = if chosen == "custom" { format!(" ({})", color.to_uppercase()) } else { String::new() };
    look.status.set_text(&format!("Active: {}{of_color} · {} Mode", capital(&chosen), capital(look.mode())));

    let modes = window::wrapping_row(8);
    for (night, button) in look.modes.iter().enumerate() {
        let all = look.clone();
        app::on_click(button.clone(), move || {
            let theme = all.theme.borrow().clone();
            all.apply(&theme, None, night == 1);
        });
        modes.clone().wrap(button);
    }
    let grid = window::grid(2, 3, 8);
    for (id, button) in &look.themes {
        let (all, id) = (look.clone(), id.clone());
        app::on_click(button.clone(), move || all.apply(&id, None, all.night.get()));
        grid.clone().cell(button);
    }

    let swatch = window::color_button();
    swatch.set_color(&color);
    let typed = gtk::text_field("").characters(8, 7).hexpand();
    typed.type_in(&color.to_uppercase());
    let (field, picked) = (typed.clone(), swatch.clone());
    swatch.on("notify::rgba", move |_| {
        if field.typed().to_uppercase() != picked.color() {
            field.type_in(&picked.color());
        }
        true
    });
    let (field, picked, all) = (typed.clone(), swatch.clone(), look.clone());
    let apply = Rc::new(move || {
        let color = format!("#{}", field.typed().trim().trim_start_matches('#'));
        // GTK would also take #abc, which the theme does not.
        if color.len() != 7 || !window::is_color(&color) {
            return all.status.set_text("Enter a valid hex color like #0D9488 or pick one with the swatch.");
        }
        picked.set_color(&color);
        all.apply("custom", Some(color), all.night.get());
    });
    let enter = apply.clone();
    typed.on("activate", move |_| {
        enter();
        true
    });
    app::on_click(look.custom.clone(), move || apply());
    let custom = window::wrapping_row(10)
        .margins(10, 12, 10)
        .hexpand()
        .wrap(&gtk::label("Custom Color:").class("heading").left())
        .wrap(&swatch)
        .wrap(&typed)
        .wrap(&look.custom);

    let workspace = window::wrapping_row(8);
    let desktop = if runtime_dir().join("ashlar-desktop-mode").exists() { "enter" } else { "tile" };
    Choices::new(&workspace, &[("enter", "◫ Glass Desktop"), ("tile", "⊞ Tile Mode")], desktop, |mode| {
        spawn(&["/usr/local/bin/ashlar-desktop", mode]);
    });
    let angles = window::wrapping_row(8);
    let status = look.status.clone();
    Choices::new(&angles, &[("90", "90° (USB-C Down)"), ("270", "270° (Left Down)")], &or("portrait_game_transform", "90"), move |angle| {
        settings::save("portrait_game_transform", angle);
        status.set_text(&format!("Portrait Game Mode locked angle set to {angle}°"));
    });

    page()
        .with(&title("Day Mode & Night Mode"))
        .with(&note("Switch between bright daytime surfaces and dark nighttime glass across the whole OS."))
        .with(&modes)
        .with(&title("Color Themes (Glass Trim & Tile Home)"))
        .with(&grid)
        .with(&gtk::row(10).class("card").with(&custom))
        .with(&look.status)
        .with(&gtk::separator())
        .with(&title("Workspace Mode"))
        .with(&workspace)
        .with(&text("Portrait Game Orientation (Controller)").class("title-3"))
        .with(&angles)
}

// ---- Display

pub fn display() -> Object {
    let saved = settings::load();
    let warmth = saved.number("night_light_temp").unwrap_or(3400.0);
    let mode = [saved.text("night_light_mode"), "off"].into_iter().find(|mode| !mode.is_empty()).unwrap_or_default().to_string();
    let slider = gtk::slider(2600.0, 5400.0, 100.0, warmth).hexpand();
    let state = text(&format!("Warmth: {warmth} K  (Mode: {})", mode.to_uppercase()));

    let filter = window::wrapping_row(8);
    let options = [("off", "Off"), ("on", "🌙 Enable Now"), ("auto", "🌇 Auto Night (7pm–7am)"), ("bed", "🛏 Bed Mode (extra dark)")];
    let (level, shown) = (slider.clone(), state.clone());
    Choices::new(&filter, &options, &mode, move |mode| {
        let warmth = level.slider_value().round();
        settings::save("night_light_temp", warmth);
        // Bed Mode remembers the mode from before, and saves its own.
        if mode != "bed" {
            settings::save("night_light_mode", mode);
        }
        spawn(&["/usr/local/bin/ashlar-nightlight", mode, &warmth.to_string()]);
        shown.set_text(&format!("Warmth: {warmth} K  (Mode: {})", mode.to_uppercase()));
    });
    let (shown, moves) = (state.clone(), Rc::new(Cell::new(0_u32)));
    when_moved(&slider, move |warmth| {
        settings::save("night_light_temp", warmth as f64);
        let mode = settings::load().text("night_light_mode").to_string();
        shown.set_text(&match mode.as_str() {
            "on" => format!("Warmth: {warmth} K"),
            "auto" => format!("Warmth: {warmth} K  (from 7 pm to 7 am)"),
            "bed" => format!("Warmth: {warmth} K  (Bed Mode has its own)"),
            _ => format!("Warmth: {warmth} K  (the filter is off: tap Enable Now to see it)"),
        });
        // A few changes a second are enough: the colors glide from one to the next.
        moves.set(moves.get() + 1);
        let (moves, this) = (moves.clone(), moves.get());
        gtk::once_after(60, move || {
            // It may have been turned off in the meantime.
            let mode = settings::load().text("night_light_mode").to_string();
            if moves.get() == this && (mode == "on" || mode == "auto") {
                spawn(&["/usr/local/bin/ashlar-nightlight", &mode, &warmth.to_string()]);
            }
        });
    });

    let automatic = window::wrapping_row(8);
    let on = if saved.flag("auto_brightness", true) { "on" } else { "off" };
    Choices::new(&automatic, &[("on", "☀ Smooth Auto-Brightness: ON"), ("off", "Manual Only")], on, |chosen| {
        settings::save("auto_brightness", chosen == "on");
        if chosen == "on" {
            spawn_shell("pgrep -x ashlar-autobrig >/dev/null || /usr/local/bin/ashlar-autobrightness &");
        }
    });
    let brightness = gtk::slider(1.0, 100.0, 5.0, power::brightness());
    when_moved(&brightness, |percent| spawn(&["brightnessctl", "set", &format!("{percent}%")]));
    let turn = |text: &str, how: &'static str| button(text, move || spawn(&["/usr/local/bin/ashlar-autorotate", how])).hexpand();

    page()
        .with(&title("Night Eye Protection (Blue-Light Filter)"))
        .with(&note("Filters harsh blue light in the evening for comfortable reading and gaming in bed."))
        .with(&filter)
        .with(&state)
        .with(&slider)
        .with(&gtk::separator())
        .with(&title("Screen Brightness & Smooth Auto-Brightness"))
        .with(&note(
            "Uses the Surface Go 2 ambient light sensor and follows the room in one slow, continuous movement. Passing \
             shadows are ignored; moving the slider teaches it what you like.",
        ))
        .with(&automatic)
        .with(&brightness)
        .with(&window::wrapping_row(10).wrap(&turn("↻ Rotate 90°", "rotate")).wrap(&turn("🔒 Toggle Rotation Lock", "lock")))
}

// ---- Keyboard

/// What the top row of the Type Cover does
const TOP_ROW: [(&str, &str); 6] = [
    ("Keyboard light", "The light under the keys. The keyboard does this by itself."),
    ("Mute, volume", "The sound of the speakers or headphones"),
    ("Play/Pause", "Pauses and goes on with the app that is playing"),
    ("Brightness", "Makes the screen darker or brighter, one step at a time, or hold the key"),
    ("PrtScn", "Saves a picture of the screen in Pictures, ready to paste"),
    ("Home to PgDn", "Moves in texts and on pages"),
];

/// What `wayfire.ini` has with the Windows key
const SHORTCUTS: [(&str, &str); 10] = [
    ("❖", "Start on the desktop, Home in Tile Mode"),
    ("❖ Space", "Search"),
    ("❖ Enter", "Terminal"),
    ("❖ D", "Glass Desktop on and off"),
    ("❖ C", "Side rail"),
    ("❖ Tab", "Switch windows"),
    ("❖ ← → ↑", "Window to a half, or as large as the screen"),
    ("❖ K", "On-screen keyboard"),
    ("❖ V", "Airborne"),
    ("❖ L", "Lock the screen"),
];

fn keys(list: &[(&str, &str)]) -> Object {
    list.iter().fold(gtk::column(8), |all, (key, what)| {
        let key = at_top(text(key).class("heading")).size(130, -1).at_most(16);
        all.with(&gtk::row(12).with(&key).with(&at_top(note(what)).hexpand()))
    })
}

pub fn keyboard() -> Object {
    let steps = window::wrapping_row(8);
    let chosen = settings::brightness_step(&settings::load()).to_string();
    Choices::new(&steps, &[("2", "Small (2 %)"), ("5", "Normal (5 %)"), ("10", "Large (10 %)")], &chosen, |step| {
        settings::save("brightness_step", step.parse().unwrap_or(5.0));
    });
    page()
        .with(&title("Top Row of the Type Cover"))
        .with(&note(
            "Look at the small light on the Fn key. Off: the top row does what is printed on it, such as volume and \
             brightness. On: it sends F1 to F12 for apps that use them. Tap Fn to switch.",
        ))
        .with(&keys(&TOP_ROW))
        .with(&gtk::separator())
        .with(&title("Brightness Keys"))
        .with(&note("How far one press goes. Below 10 % a step is never more than 2 %, as the eye sees every change there."))
        .with(&steps)
        .with(&gtk::separator())
        .with(&title("Shortcuts"))
        .with(&note("❖ is the Windows key."))
        .with(&keys(&SHORTCUTS))
        .with(&gtk::separator())
        .with(&title("On-Screen Keyboard"))
        .with(&window::wrapping_row(8).wrap(&button("⌨ Show or Hide", || spawn(&["/usr/local/bin/keyboardpop", "toggle"]))))
}

// ---- Sound

/// Finds the speakers themselves (HW_ID), or the tuned output (EQ_ID), in what `wpctl status` prints.
const FIND_HARDWARE: &str = r#"HW_ID=$(wpctl status | awk '/Sinks:/{s=1;next} /Sources:|Filters:|Streams:|Video/{s=0} s && /Built-in Audio|ALC298/{for(i=1;i<=NF;i++) if($i ~ /^[0-9]+\.$/){sub(/\.$/,"",$i); print $i; exit}}')"#;
const FIND_TUNED: &str = r#"EQ_ID=$(wpctl status | awk '/ashlar_surface_eq/ && /Audio\/Sink/{for(i=1;i<=NF;i++) if($i ~ /^[0-9]+\.$/){sub(/\.$/,"",$i); print $i; exit}}')"#;
const FIND_VOLUME: &str = "VOL=$(wpctl get-volume @DEFAULT_AUDIO_SINK@ 2>/dev/null | awk '{print $2}')";

pub fn audio() -> Object {
    let on = settings::load().flag("speaker_dsp", true);
    let says = |on: bool| if on { "Speaker Enhancement: ON (Studio DSP active)" } else { "Speaker Enhancement: OFF (Raw hardware output)" };
    let state = text(says(on));
    let tuning = window::wrapping_row(10);
    let shown = state.clone();
    let options = [("on", "✨ Enhanced Studio Speakers (Recommended)"), ("off", "Raw Flat Output")];
    Choices::new(&tuning, &options, if on { "on" } else { "off" }, move |chosen| {
        let on = chosen == "on";
        settings::save("speaker_dsp", on);
        shown.set_text(says(on));
        let use_it = |id: &str| format!(r#"if [[ -n "${id}" ]]; then wpctl set-default "${id}"; wpctl set-mute "${id}" 0; [[ -n "$VOL" ]] && wpctl set-volume "${id}" "$VOL"; fi"#);
        spawn_shell(&if on {
            let full = r#"[[ -n "$HW_ID" ]] && wpctl set-mute "$HW_ID" 0 && wpctl set-volume "$HW_ID" 1.0"#;
            format!("{FIND_VOLUME}; {FIND_HARDWARE}; {FIND_TUNED}; {full}; {}", use_it("EQ_ID"))
        } else {
            format!("{FIND_VOLUME}; {FIND_HARDWARE}; {}", use_it("HW_ID"))
        });
    });

    let slider = gtk::slider(0.0, 100.0, 5.0, 55.0);
    let level = slider.clone();
    gtk::in_background(|| volume(&output(2, &["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]).1), move |now| {
        if let Some(now) = now {
            level.set_slider(now);
        }
        // Only from now on: showing the volume must not change it.
        when_moved(&level, |percent| {
            spawn_shell(&format!("wpctl set-mute @DEFAULT_AUDIO_SINK@ 0 && wpctl set-volume @DEFAULT_AUDIO_SINK@ {percent}%"));
        });
    });
    page()
        .with(&title("Surface Go 2 Studio Speaker Tuning"))
        .with(&note(
            "PipeWire multiband DSP (+5.5 dB warm bass, 92 Hz rattle filter, vocal clarity & high-end sparkle) tuned \
             specifically for Surface Go 2 front-firing speakers.",
        ))
        .with(&tuning)
        .with(&state)
        .with(&gtk::separator())
        .with(&title("Master Volume"))
        .with(&slider)
        .with(&button("🔇 Toggle Mute", || spawn(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])))
}

// ---- Network

/// Finds and pairs Bluetooth devices
struct Bluetooth {
    search: Object,
    state: Object,
    list: Object,
    found: RefCell<Vec<Object>>,
}

impl Bluetooth {
    fn search(self: &Rc<Self>) {
        self.search.enable(false);
        self.state.set_text("Searching for 10 seconds. Put the device in pairing mode…");
        for device in self.found.take() {
            self.list.take_out(&device);
        }
        let work = || {
            output(8, &["bluetoothctl", "power", "on"]);
            output(15, &["bluetoothctl", "--timeout", "10", "scan", "on"]);
            settings::bluetooth_devices(&output(8, &["bluetoothctl", "devices"]).1)
        };
        let all = self.clone();
        gtk::in_background(work, move |devices| {
            all.search.enable(true);
            all.state.set_text(if devices.is_empty() { "No devices found. Check pairing mode and try again." } else { "Tap a device to pair it." });
            for (address, name) in devices {
                let bluetooth = all.clone();
                let device = button(&name.clone(), move || bluetooth.pair(&address, &name));
                all.list.clone().with(&device);
                all.found.borrow_mut().push(device);
            }
        });
    }

    fn pair(&self, address: &str, name: &str) {
        self.state.set_text(&format!("Pairing with {name}…"));
        let (address, name, state) = (address.to_string(), name.to_string(), self.state.clone());
        let work = move || {
            output(25, &["bluetoothctl", "--agent", "NoInputNoOutput", "--timeout", "20", "pair", &address]);
            output(8, &["bluetoothctl", "trust", &address]);
            output(15, &["bluetoothctl", "--timeout", "10", "connect", &address]);
            output(8, &["bluetoothctl", "info", &address]).1.contains("Connected: yes")
        };
        gtk::in_background(work, move |connected| {
            state.set_text(&match connected {
                true => format!("{name} is connected."),
                false => format!("Could not connect to {name}. Put it in pairing mode and try again."),
            });
        });
    }
}

pub fn wifi() -> Object {
    let panel = WifiPanel::new(None, || ());
    let list = panel.widget.clone();
    std::mem::forget(panel); // The page is there for as long as the program runs.
    let bluetooth = Rc::new(Bluetooth {
        search: gtk::button("🎧 Pair Bluetooth Device").hexpand(),
        state: note(""),
        list: gtk::column(6),
        found: RefCell::default(),
    });
    let all = bluetooth.clone();
    app::on_click(bluetooth.search.clone(), move || all.search());
    let share = main_button("📡 Open LocalSend (Share Files)", || spawn(&["/usr/local/bin/localsend"])).hexpand();
    page()
        .with(&title("Wi-Fi Networks"))
        .with(&list)
        .with(&gtk::separator())
        .with(&title("LocalSend & Bluetooth"))
        .with(&window::wrapping_row(10).wrap(&share).wrap(&bluetooth.search))
        .with(&bluetooth.state)
        .with(&bluetooth.list)
}

// ---- Battery

pub fn power() -> Object {
    let battery = power::battery();
    let level = battery.percent.map_or("AC Power".into(), |percent| format!("{percent}% ({})", battery.state));
    let state = text("");
    let profiles = window::wrapping_row(8);
    let options = [("battery", "🌿 Battery Saver"), ("balanced", "⚡ Balanced"), ("performance", "🚀 Performance")];
    let read = || settings::power(&output(8, &["/usr/local/sbin/ashlar-power", "status"]).1).1;
    let shown = state.clone();
    Choices::new(&profiles, &options, &power::mode(), move |profile| {
        let shown = shown.clone();
        let change = move || {
            output(20, &["sudo", "/usr/local/sbin/ashlar-power", profile]);
            read()
        };
        gtk::in_background(change, move |state| shown.set_text(&state));
    });
    let shown = state.clone();
    gtk::in_background(read, move |state| shown.set_text(&state));
    page()
        .with(&title("Battery & Energy Efficiency"))
        .with(&text(&format!("Current Battery: {level}")).class("heading"))
        .with(&note(
            "Plugged in switches to Performance. Unplugged switches to Balanced. At 30% it switches to Battery Saver \
             and stays there until the battery is above 35% or you plug in. Choosing one holds until the next of those.",
        ))
        .with(&profiles)
        .with(&state)
}

// ---- Lock screen

const NEW_PIN: &str = "New PIN (4–12 digits)";

/// Saves this PIN, or removes the one there is. Says whether it worked, and what to tell the user.
fn change_pin(entered: &str, new: Option<&str>) -> (bool, String) {
    let answer = match new {
        Some(new) => approve::ask("pin-set", &format!("{entered}\n{new}\n")),
        None => approve::ask("pin-clear", &format!("{entered}\n")),
    };
    match answer.as_deref().and_then(|answer| answer.split_once(' ')) {
        Some((word, text)) => (word == "done", text.into()),
        None => (false, "Could not change the PIN. Try again.".into()),
    }
}

pub fn security() -> Object {
    let enrolled = Path::new(FACE_FILE).exists();
    let face = text(if enrolled { "Status: Enrolled ✓" } else { "Status: Not enrolled yet" });
    let shown = face.clone();
    let remove = button("Remove Face", move || {
        let shown = shown.clone();
        gtk::in_background(|| output(120, &["sudo", approve::PROGRAM, "face-remove"]), move |_| {
            shown.set_text(if Path::new(FACE_FILE).exists() { "Your face was not removed." } else { "Status: Removed" });
        });
    });
    let faces = window::wrapping_row(8)
        .wrap(&main_button("👁 Enroll My Face", || in_terminal("sudo /usr/local/bin/ashlar-approve face-enroll")))
        .wrap(&button("Test IR Verify", || in_terminal("sudo /usr/local/bin/ashlar-approve face-check >/dev/null && echo 'MATCHED!' || echo 'NO MATCH'")))
        .wrap(&remove.class("destructive-action"));

    let is_set = Safe::default().is_set();
    let old = gtk::password_field("Current PIN");
    old.show(is_set);
    let pin = gtk::password_field(NEW_PIN);
    let state = text(if is_set { "PIN set ✓" } else { "No PIN set (unlocks on swipe)" });
    // Whoever picks up the unlocked tablet must not be able to change the PIN, so both buttons ask for the current one.
    let busy = Rc::new(Cell::new(false));
    let change = {
        let (old, pin, state) = (old.clone(), pin.clone(), state.clone());
        move |new: Option<String>| {
            if busy.replace(true) {
                return;
            }
            let entered = old.typed().trim().to_string();
            state.set_text("Checking…");
            let (old, pin, state, busy) = (old.clone(), pin.clone(), state.clone(), busy.clone());
            gtk::in_background(move || change_pin(&entered, new.as_deref()), move |(done, text)| {
                busy.set(false);
                state.set_text(&text);
                old.clear_typed();
                if done {
                    pin.clear_typed();
                    old.show(Safe::default().is_set());
                }
            });
        }
    };
    let (field, shown, set) = (pin.clone(), state.clone(), change.clone());
    let save = main_button("Save PIN", move || {
        let typed = field.typed().trim().to_string();
        if settings::is_pin(&typed) {
            set(Some(typed));
        } else {
            shown.set_text("Not saved: a PIN has 4 to 12 digits, and nothing else.");
        }
    });
    let shown = state.clone();
    let clear = button("Clear PIN", move || {
        if disk::is_encrypted() {
            shown.set_text("Not cleared: the encrypted drive opens by itself at the start, so without a PIN it is open to everybody.");
        } else {
            change(None);
        }
    });
    let (administrators, refresh) = administrators();
    page()
        .with(&title("Surface Go 2 IR Face Unlock"))
        .with(&note(
            "Uses the Surface Go 2 infrared camera (OV7251 + TPS68470 IR LED). Once enrolled, Ashlar OS automatically \
             locks on boot and unlocks hands-free when you look at the screen!",
        ))
        .with(&face)
        .with(&faces)
        .with(&gtk::separator())
        .with(&title("Touch Lock Screen PIN"))
        .with(&note(
            "With a PIN, AshlarOS also asks for it, or for your face, before anything is installed or changed in the \
             system, no matter which program or AI wants to. Use 6 digits or more.",
        ))
        .with(&old)
        .with(&pin)
        .with(&window::wrapping_row(8).wrap(&save).wrap(&clear))
        .with(&state)
        .with(&gtk::separator())
        .with(&protection(refresh))
        .with(&gtk::separator())
        .with(&administrators)
}

/// Encryption, Secure Boot and the firewall
fn protection(rights_changed: impl Fn() + Clone + 'static) -> Object {
    let secure = match disk::secure_boot() {
        Some(true) => "Secure Boot: on ✓  The tablet starts only signed systems.",
        Some(false) => "Secure Boot: off. The tablet starts any system.",
        None => "Secure Boot: this device does not have it.",
    };
    let wall = text("Firewall: …");
    let shown = wall.clone();
    let is_active = || output(5, &["systemctl", "is-active", "ashlar-firewall.service"]).0;
    gtk::in_background(is_active, move |on| {
        shown.set_text(if on { "Firewall: on ✓  Other devices reach only what they need." } else { "Firewall: OFF. Restart the tablet to switch it on." });
    });
    let part = gtk::column(12)
        .with(&title("Protection of This Tablet"))
        .with(&text(disk::protection()))
        .with(&text(secure))
        .with(&wall)
        .with(&text(&last_update()));
    if !disk::is_encrypted() {
        return part.with(&note("A drive can only be encrypted while AshlarOS is installed from the USB drive, which erases it."));
    }
    let key = text("").selectable().class("heading");
    let state = text("");
    let (shown, said) = (key.clone(), state.clone());
    let make = button("Make a New Recovery Key", move || {
        let (shown, said, rights_changed) = (shown.clone(), said.clone(), rights_changed.clone());
        said.set_text("Working…");
        gtk::in_background(|| output(200, &["sudo", "/usr/local/sbin/ashlar-disk", "recovery-key"]), move |(done, printed)| {
            rights_changed();
            shown.set_text(if done { &printed } else { "" });
            said.set_text(if done {
                "Write it down now, and keep it away from the tablet. It is not shown again, and the key before no longer works."
            } else {
                "No new key was made. The one you have still works."
            });
        });
    });
    part.with(&note(
        "The recovery key opens the drive when the tablet asks for it at the start, for example after its firmware settings \
         were changed. You type it on the Type Cover.",
    ))
    .with(&window::wrapping_row(8).wrap(&make))
    .with(&key)
    .with(&state)
}

/// `ashlar-self-update` installs nothing that is not signed.
fn last_update() -> String {
    let time = std::fs::read_to_string("/var/lib/ashlar/signed-time").ok().and_then(|time| time.trim().parse().ok());
    let last = time.map(|time| clock::text_at(time, " The last one is from %B %-d, %Y.")).unwrap_or_default();
    format!("Updates: signed ✓  Only versions signed by the maker are installed.{last}")
}

/// Which programs are administrator now, and a button that ends it. Also gives what looks again.
fn administrators() -> (Object, impl Fn() + Clone + 'static) {
    let (state, saved) = (text("…"), text(""));
    let times = window::wrapping_row(8);
    let options = [
        ("0", "Ask Every Time"),
        ("5", "5 Minutes"),
        ("15", "15 Minutes"),
        ("60", "1 Hour"),
        ("240", "4 Hours"),
        ("lock", "Until I Lock"),
        ("always", "⚠ Unlimited"),
    ];
    // The buttons and what looks again need each other.
    let look_again: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let (shown, after) = (saved.clone(), look_again.clone());
    let choices = Choices::new(&times, &options, "", move |chosen| {
        let (shown, after) = (shown.clone(), after.clone());
        shown.set_text("Enter your PIN in the window…");
        gtk::in_background(move || approve::ask(&format!("admin-for-{chosen}"), ""), move |answer| {
            shown.set_text(&answer.unwrap_or("Nothing was changed. Try again.".into()));
            // Also puts the mark back when it was refused
            if let Some(look) = &*after.borrow() {
                look();
            }
        });
    });
    let refresh = {
        let state = state.clone();
        move || {
            let (state, choices) = (state.clone(), choices.clone());
            gtk::in_background(|| approve::ask("admin-state", ""), move |answer| {
                choices.mark(answer.as_deref().and_then(|answer| answer.split_whitespace().nth(2)).unwrap_or_default());
                state.set_text(&answer.map_or("Could not find out.".into(), |answer| approve::state_text(&answer)));
            });
        }
    };
    refresh();
    look_again.replace(Some(Rc::new(refresh.clone())));
    let (again, look) = (refresh.clone(), refresh.clone());
    let stop = button("End Administrator Rights Now", move || {
        let again = again.clone();
        gtk::in_background(|| approve::ask("admin-stop", ""), move |_| again());
    });
    let part = gtk::column(12)
        .with(&title("Administrator Rights"))
        .with(&note(
            "Nothing is administrator until your PIN or face allows it. Choose how long one approval lasts. It also ends when \
             the screen is locked. Unlimited is different: every program, download or AI can then change everything on this \
             tablet without asking, also after a restart and while it is locked. Changing this always needs your PIN.",
        ))
        .with(&times)
        .with(&saved)
        .with(&state)
        .with(&window::wrapping_row(8).wrap(&stop.class("destructive-action")).wrap(&button("Look Again", look)));
    (part, refresh)
}

// ---- Apps

pub fn apps() -> Object {
    let game = |text: &str, id: &'static str| button(text, move || spawn(&["/usr/local/bin/ashlar-games", "launch", id])).hexpand();
    let agents = window::grid(1, 3, 8);
    for (id, name) in
        [("claude", "Claude Code"), ("agy", "Antigravity"), ("grok", "Grok"), ("gemini", "Gemini CLI"), ("codex", "Codex"), ("opencode", "OpenCode")]
    {
        agents.clone().cell(&button(name, move || in_terminal(&format!("/usr/local/bin/ashlar-agents signin {id}"))));
    }
    let store = main_button("🛒 Open Ashlar App Store", || spawn(&["/usr/local/bin/ashlar-store"])).hexpand();
    let steam = button("🎮 Install Steam (multilib)", || spawn(&["/usr/local/bin/ashlar-store", "--install", "steam"])).hexpand();
    page()
        .with(&title("Apps & Graphical Store"))
        .with(&window::wrapping_row(10).wrap(&store).wrap(&steam))
        .with(&gtk::separator())
        .with(&title("Brightguard & Ember OS"))
        .with(&window::wrapping_row(8).wrap(&game("⚔ Brightguard", "brightguard")).wrap(&game("🎮 Ember OS", "ember")))
        .with(&gtk::separator())
        .with(&title("Airborne Voice AI & Subscriptions"))
        .with(&button("🎙 Open Airborne", || spawn(&["/usr/local/bin/airborne-voice", "open"])))
        .with(&note("Install & sign in to an AI agent:"))
        .with(&agents)
}

// ---- System

fn time_zone() -> Object {
    let mut zones = settings::time_zones();
    let link = std::fs::read_link("/etc/localtime").unwrap_or_default().to_string_lossy().into_owned();
    let current = link.split_once("zoneinfo/").map_or("UTC", |(_, zone)| zone).to_string();
    let chosen = zones.iter().position(|zone| *zone == current).unwrap_or_else(|| {
        zones.insert(0, current);
        0
    });
    let (list, state) = (gtk::choice(&zones, chosen).searchable().hexpand(), note(""));
    let (picked, shown) = (list.clone(), state.clone());
    list.on("notify::selected", move |_| {
        let Some(zone) = zones.get(picked.chosen()).cloned() else { return true };
        let shown = shown.clone();
        let work = move || {
            let worked = output(20, &["sudo", "/usr/local/sbin/ashlar-timesync", "set-tz", &zone]).0;
            output(5, &["sudo", "touch", "/var/lib/ashlar/timezone-set"]);
            if worked { format!("Time zone set to {zone}.") } else { "Could not change the time zone.".into() }
        };
        gtk::in_background(work, move |result: String| shown.set_text(&result));
        true
    });
    gtk::column(12).with(&title("Time Zone")).with(&list).with(&state)
}

fn support() -> Object {
    let state = note("");
    let shown = state.clone();
    let open = main_button("☕ Buy Me a Coffee", move || {
        spawn_shell(&format!("/usr/local/bin/ashlar-browser {SUPPORT} || xdg-open {SUPPORT}"));
        shown.set_text("Opening Buy Me a Coffee in the browser…");
    });
    let shown = state.clone();
    let copy = button("Copy Link", move || {
        window::copy(SUPPORT);
        shown.set_text("Support link copied to the clipboard.");
    });
    gtk::column(12)
        .with(&title("About & Support"))
        .with(&note("Ashlar OS is crafted by Wilson Samiano for the Surface Go 2. If it helps you, you can support the work with a coffee."))
        .with(&text(SUPPORT).class("support-url"))
        .with(&window::wrapping_row(8).wrap(&open.hexpand()).wrap(&copy.hexpand()))
        .with(&state)
}

pub fn system() -> Object {
    let version = std::fs::read_to_string("/etc/ashlar-version").unwrap_or("dev".into());
    let memory = ashlar_native::used_memory().zip(ashlar_native::whole_memory());
    let memory = memory.map_or("Unknown".into(), |(used, all)| format!("{used} MB / {all} MB used"));
    let end = |text: &str, words: &'static [&'static str]| button(text, move || spawn(words)).hexpand();
    let ends = window::wrapping_row(8)
        .wrap(&end("🔒 Lock", &["/usr/local/bin/ashlar-lock"]))
        .wrap(&end("↻ Reboot", &["systemctl", "reboot"]))
        .wrap(&end("⏻ Power Off", &["systemctl", "poweroff"]).class("destructive-action"));
    page()
        .with(&title(&format!("Ashlar OS {} — Surface Go 2", version.trim())))
        .with(&text(&format!("Live Memory: {memory}")).class("heading"))
        .with(&gtk::separator())
        .with(&time_zone())
        .with(&gtk::separator())
        .with(&updates::part())
        .with(&gtk::separator())
        .with(&changes::part())
        .with(&gtk::separator())
        .with(&support())
        .with(&gtk::separator())
        .with(&ends)
}

/// For the parts that read JSON
pub fn has(json: &Json, key: &str) -> bool {
    match json.get(key) {
        Some(Json::Text(text)) => !text.is_empty(),
        Some(Json::Bool(on)) => *on,
        _ => false,
    }
}

/// Texts and buttons at the top of their row, for rows with several lines
pub fn at_top(widget: Object) -> Object {
    widget.valign(Align::Start)
}
