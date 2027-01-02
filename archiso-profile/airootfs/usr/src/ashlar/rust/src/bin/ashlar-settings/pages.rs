//! The pages of Settings, except for the updates and the changes made on this tablet

use crate::app::{self, Pick, button, fact, group, line, line_above, line_unfolds, line_with, main_button, note, switch, text, title};
use crate::gtk::{self, Align, Fit, Object, Style, app as window};
use crate::wifi::WifiPanel;
use crate::{changes, face, finger, updates};
use ashlar_native::accounts::{Person, face_file, my_uid};
use ashlar_native::defaults::{self, Choice, KINDS, Kind};
use ashlar_native::device::Device;
use ashlar_native::limits::{self, Account, Limit};
use ashlar_native::settings::{self, capital};
use ashlar_native::store::{self, Installed};
use ashlar_native::approve::{self, Safe};
use ashlar_native::light::Sensor;
use ashlar_native::nightlight::{BED_ENDS, WITH_NIGHT_MODE};
use ashlar_native::power::ChargeLimit;
use ashlar_native::rest;
use ashlar_native::{clipboard, clock, disk, json::Json, output, png, power, screens, spawn, spawn_shell, theme, wallpapers};
use std::cell::{Cell, RefCell};
use std::process::Command;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const SUPPORT: &str = "https://buymeacoffee.com/wilsonsamiano";
/// Written by `faceunlock enroll`

pub fn page() -> Object {
    gtk::column(14).class("settings-content").margins(18, 18, 22)
}

/// Calls the function once the finger rests on a slider, so that not every step on the way is a program that runs.
pub fn when_moved(slider: &Object, call: impl Fn(i64) + 'static) {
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
            button.set_class("chosen", *id == *self.theme.borrow());
        }
    }

    fn apply(self: &Rc<Self>, theme: &str, color: Option<String>, night: bool) {
        self.theme.replace(theme.into());
        self.night.set(night);
        self.mark();
        self.status.show(true);
        self.status.set_text(&format!("Applying {}…", self.name()));
        let number = NEWEST.fetch_add(1, Ordering::SeqCst) + 1;
        let color = color.unwrap_or_else(|| settings::load().text("custom_hex").to_string());
        let words: [String; 3] = match theme {
            "custom" => ["custom".into(), if color.is_empty() { "#47857c".into() } else { color }, self.mode().into()],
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
                look.status.set_text(if worked { "" } else { "Could not apply that theme." });
                look.status.show(!worked);
            }
        });
    }
}

/// The desktop background: those of AshlarOS, or a picture of the user's own
fn background(saved: &Json) -> (Object, Object) {
    const OWN: &str = "It looks the same by day and at night.";
    /// Also turned, it covers the screen of the tablet.
    const MOST: i32 = 2160;
    enum New {
        Ours(&'static str),
        File(std::path::PathBuf),
    }
    let state = note(OWN);
    let choose = gtk::button("Choose…");
    let grid = window::grid(3, 5, 8);
    let ours = wallpapers::ALL.into_iter().chain([("theme", "Aurora, in the colors of the theme")]);
    let tiles: Rc<Vec<(&'static str, Object)>> = Rc::new(ours.map(|(id, name)| {
        let picture = gtk::texture_from_file(&wallpapers::preview(id)).map_or_else(|| gtk::label(name), |small| gtk::picture(&small, Fit::Cover));
        // On top of an empty place, as the picture alone would want its full size.
        let place = gtk::overlay(&gtk::column(0).size(92, 76)).class("wall-picture").clipped();
        place.add_overlay(&picture);
        let tile = gtk::button_with(&place).class("flat").class("wall").tooltip(name);
        grid.clone().cell(&tile);
        (id, tile)
    }).collect());
    let mark = {
        let tiles = tiles.iter().map(|(id, tile)| (*id, tile.clone())).collect::<Vec<_>>();
        move |chosen: &str| tiles.iter().for_each(|(id, tile)| tile.set_class("chosen", *id == chosen))
    };
    mark(match saved.text("wallpaper") {
        "" => "theme",
        chosen => chosen,
    });
    let change = {
        let (state, choose) = (state.clone(), choose.clone());
        Rc::new(move |new: New| {
            let (state, choose, mark) = (state.clone(), choose.clone(), mark.clone());
            state.set_text("One moment…");
            choose.enable(false);
            let work = move || {
                let _one = APPLYING.lock();
                let show = |what: &std::ffi::OsStr| {
                    Command::new("/usr/local/bin/ashlar-theme").arg("wallpaper").arg(what).status().is_ok_and(|status| status.success())
                };
                let file = match new {
                    New::Ours(id) => return show(id.as_ref()).then_some(id),
                    New::File(file) => file,
                };
                let picture = window::read_picture(&file, MOST)?;
                let new = ashlar_native::runtime_dir().join("ashlar-new-wallpaper.png");
                let worked = png::write_fast(&new, &picture).is_some() && show(new.as_os_str());
                let _ = std::fs::remove_file(&new);
                worked.then_some("own")
            };
            gtk::in_background(work, move |worked| {
                choose.enable(true);
                state.set_text(if worked.is_some() { OWN } else { "This picture could not be opened. Try a JPEG or PNG." });
                if let Some(chosen) = worked {
                    mark(chosen);
                }
            });
        })
    };
    for (id, tile) in tiles.iter() {
        let (id, change) = (*id, change.clone());
        app::on_click(tile.clone(), move || change(New::Ours(id)));
    }
    app::on_click(choose.clone(), move || {
        let new = change.clone();
        if let Some(window) = app::window() {
            window::pick_picture(&window, "Choose a Background", move |file| new(New::File(file)));
        }
    });
    let moves = [saved.text("wallpaper_moves"), "charging"].into_iter().find(|moves| !moves.is_empty()).unwrap_or_default().to_string();
    let moves = Pick::new(&[("charging", "While charging"), ("always", "Always"), ("never", "Never")], &moves, |moves| settings::save("wallpaper_moves", moves));
    let moves = line("Movement", "Garden Paradise moves while you see the desktop", &moves.list);
    (grid, gtk::column(0).class("group").with(&line_with("Your own picture", Some(&state), &choose)).with(&moves))
}

pub fn look() -> Object {
    let saved = settings::load();
    let or = |key: &str, otherwise: &str| [saved.text(key), otherwise].into_iter().find(|text| !text.is_empty()).unwrap_or_default().to_string();
    let (chosen, color) = (or("theme", "crystal"), or("custom_hex", "#47857c"));
    // The last one has the user's own color.
    let own = Style::new(601);
    let dots: String = theme::themes().iter().map(|theme| format!(".dot-{} {{ background: {}; }}\n", theme.id, theme.accent)).collect();
    let paint = move |color: &str| own.load(&format!("{dots}.dot-custom {{ background: {}; }}", theme::custom(color).accent));
    paint(&color);
    let grid = window::grid(4, 8, 6);
    let first = ("auto".to_string(), "The color of the background".to_string());
    let names = std::iter::once(first).chain(theme::themes().into_iter().map(|theme| (theme.id, theme.name))).chain([("custom".into(), "Your Color".into())]);
    let themes = names.map(|(id, name)| {
        let button = gtk::button("").class("flat").class("theme-dot").class(&format!("dot-{id}")).size(44, 44).centered().tooltip(&name);
        let name = if id == "custom" { "Yours".into() } else { capital(&id) };
        grid.clone().cell(&gtk::column(4).with(&button).with(&gtk::label(&name).class("dim-label")));
        (id, button)
    });
    let look = Rc::new(Look {
        theme: RefCell::new(chosen),
        night: Cell::new(saved.text("color_mode") == "night"),
        status: note(""),
        themes: themes.collect(),
    });
    look.mark();
    look.status.show(false);
    for (id, button) in &look.themes {
        let (all, id) = (look.clone(), id.clone());
        app::on_click(button.clone(), move || all.apply(&id, None, all.night.get()));
    }
    let all = look.clone();
    let night = switch(look.night.get(), move |on| {
        if on != all.night.get() {
            let theme = all.theme.borrow().clone();
            all.apply(&theme, None, on);
        }
    });
    // The night light changes it, too.
    let (all, shown) = (look.clone(), night.clone());
    app::when_back(move || {
        all.night.set(settings::is_night());
        shown.switch_to(all.night.get());
    });
    let picker = window::color_button();
    picker.set_color(&theme::custom(&color).accent);
    let (picked, all) = (picker.clone(), look.clone());
    picker.on("notify::rgba", move |_| {
        let color = picked.color();
        paint(&color);
        all.apply("custom", Some(color), all.night.get());
        true
    });

    let glass = gtk::slider(0.0, 100.0, 1.0, (theme::frost(&saved) * 100.0).round()).hexpand();
    let solid = gtk::slider(*theme::WINDOWS.start(), *theme::WINDOWS.end(), 1.0, theme::windows_solid(&saved)).hexpand();
    let small = |words: &str| gtk::label(words).class("dim-label");
    // The number is there to set another device the same.
    let pane = |slider: &Object, what: &'static str, from: &str, to: &str| {
        let percent = gtk::label(&format!("{:.0} %", slider.slider_value())).class("percent");
        let (shown, moves) = (percent.clone(), Rc::new(Cell::new(0_u32)));
        when_moved(slider, move |value| {
            shown.set_text(&format!("{value} %"));
            moves.set(moves.get() + 1);
            let (moves, this) = (moves.clone(), moves.get());
            // Every window gets its new glass, so not at each step of the finger.
            gtk::once_after(180, move || {
                if moves.get() == this {
                    gtk::in_background(move || {
                        let _one = APPLYING.lock();
                        let _ = Command::new("/usr/local/bin/ashlar-theme").args([what, &value.to_string()]).status();
                    }, |_| ());
                }
            });
        });
        gtk::row(8).with(&small(from)).with(slider).with(&small(to)).with(&percent)
    };
    let glass = pane(&glass, "glass", "Clear", "Frosted");
    let solid = pane(&solid, "windows", "Frosted", "Solid");
    let angle = Pick::new(&[("90", "USB-C side down"), ("270", "Left side down")], &or("portrait_game_transform", "90"), |angle| {
        settings::save("portrait_game_transform", angle);
    });
    let (pictures, own_picture) = background(&saved);
    page()
        .with(&title("Background"))
        .with(&pictures)
        .with(&own_picture)
        .with(&title("Colors"))
        .with(&grid)
        .with(&look.status)
        .with(&group(&[
            &line("Night Mode", "Dark windows. It can also come with the night light: see Display.", &night),
            &line("Your own color", "Pick any color", &picker),
            &line_above("Title bars and menus", &note("The taskbar, Start and Home have the same glass"), &glass),
            &line_above("Windows", &note("Files, Terminal, Settings and all other apps of AshlarOS"), &solid),
        ]))
        .with(&title("Games"))
        .with(&group(&[&line("Upright games", "How you hold the device in Portrait Game Mode", &angle.list)]))
}

// ---- Display

pub fn display() -> Object {
    let saved = settings::load();
    let warmth = saved.number("night_light_temp").unwrap_or(3400.0);
    let mode = [saved.text("night_light_mode"), "off"].into_iter().find(|mode| !mode.is_empty()).unwrap_or_default().to_string();
    let slider = gtk::slider(2600.0, 5400.0, 100.0, warmth).hexpand();
    let state = note(&format!("{warmth} K"));

    let options = [("off", "Off"), ("on", "On"), ("auto", "7 pm to 7 am"), ("bed", "Bed Mode")];
    let level = slider.clone();
    let filter = Pick::new(&options, &mode, move |mode| {
        let warmth = level.slider_value().round();
        settings::save("night_light_temp", warmth);
        // Bed Mode remembers the mode from before, and saves its own.
        if mode != "bed" {
            settings::save("night_light_mode", mode);
        }
        spawn(&["/usr/local/bin/ashlar-nightlight", mode, &warmth.to_string()]);
    });
    let (shown, moves) = (state.clone(), Rc::new(Cell::new(0_u32)));
    when_moved(&slider, move |warmth| {
        settings::save("night_light_temp", warmth as f64);
        let mode = settings::load().text("night_light_mode").to_string();
        shown.set_text(&match mode.as_str() {
            "on" | "auto" => format!("{warmth} K"),
            "bed" => format!("{warmth} K. Bed Mode has its own."),
            _ => format!("{warmth} K. You see it once Night Light is on."),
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

    let automatic = switch(saved.flag("auto_brightness", true), |on| {
        settings::save("auto_brightness", on);
        if on {
            spawn_shell("pgrep -x ashlar-autobrig >/dev/null || /usr/local/bin/ashlar-autobrightness &");
        }
    });
    let brightness = gtk::slider(1.0, 100.0, 5.0, power::brightness());
    when_moved(&brightness, |percent| spawn(&["brightnessctl", "set", &format!("{percent}%")]));
    let is_locked = output(5, &["/usr/local/bin/ashlar-autorotate", "status"]).1.trim() == "locked";
    // The command turns it into the other one.
    let lock = switch(is_locked, |_| spawn(&["/usr/local/bin/ashlar-autorotate", "lock"]));
    let turn = button("Turn", || spawn(&["/usr/local/bin/ashlar-autorotate", "rotate"]));

    let page = page();
    // Only when there is another one
    let page = match screens::mode() {
        Some(mode) => {
            let way = Pick::new(&screens::Mode::ALL, mode.id(), |id| {
                if let Some(mode) = screens::Mode::from(id) {
                    let _ = screens::set(mode);
                }
            });
            page.with(&title("Other Screen")).with(&group(&[&line("Show", "Some laptops have a key for this, with two screens on it.", &way.list)]))
        }
        None => page,
    };
    let together = switch(saved.flag(WITH_NIGHT_MODE, true), |on| settings::save(WITH_NIGHT_MODE, on));
    let ends = switch(saved.flag(BED_ENDS, true), |on| settings::save(BED_ENDS, on));
    let morning = if Sensor::find().is_some() { "As soon as it is bright around you, since a screen this dark can't be read then" } else { "At 8 in the morning, as this device has no light sensor" };
    page.with(&title("Brightness"))
        .with(&group(&[&line_above("Screen", &note("The keys and the side rail change it, too"), &brightness), &line("Automatic", "Follows the light in the room. Moving the slider teaches it what you like.", &automatic)]))
        .with(&title("Night Light"))
        .with(&group(&[
            &line("Less blue light", "Warmer colors. Bed Mode is also as dark as the screen goes.", &filter.list),
            &line("End Bed Mode by day", morning, &ends),
            &line("Night Mode with it", "Windows turn dark when the colors get warm, and bright again after that", &together),
            &line_above("Warmth", &state, &slider),
        ]))
        .with(&title("Rotation"))
        .with(&group(&[
            &line("Lock rotation", "The picture stays as it is when you turn the device", &lock),
            &line("Turn by 90°", "", &turn),
        ]))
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

/// The same on the HP EliteBook
const TOP_ROW_HP: [(&str, &str); 7] = [
    ("Two screens", "Another screen: side by side, the same on both, or only this one"),
    ("Brightness", "Makes the screen darker or brighter, one step at a time, or hold the key"),
    ("Volume", "The sound of the speakers or headphones, like the buttons on the side"),
    ("Microphone", "Switches it off, so that no app can hear anything, and on again"),
    ("Calendar", "Opens the calendar in the taskbar"),
    ("Screen", "Keyboard and pointer go to your other computer, and back (Ashlar Link)"),
    ("Answer, hang up", "Left to the apps for calls"),
];

/// What the top row does on other laptops and PCs (such as the Dell XPS 15 9560)
const TOP_ROW_PC: [(&str, &str); 6] = [
    ("Mute, volume", "The sound of the speakers or headphones"),
    ("Play/Pause, skip", "Pauses, goes on, or skips with the app that is playing"),
    ("Two screens", "Another screen: side by side, the same on both, or only this one"),
    ("Keyboard light", "The light under the keys. The laptop does this by itself."),
    ("Brightness", "Makes the screen darker or brighter, one step at a time, or hold the key"),
    ("PrtScn", "Saves a picture of the screen in Pictures, ready to paste"),
];

/// What `wayfire.ini` has with the Windows key
const SHORTCUTS: [(&str, &str); 11] = [
    ("❖", "Start on the desktop, or back from Home"),
    ("❖ Space", "Search"),
    ("❖ Enter", "Terminal"),
    ("❖ D", "Glass Desktop on and off"),
    ("❖ C", "Side rail"),
    ("❖ Tab", "Switch windows"),
    ("❖ ← → ↑", "Window to a half, or as large as the screen"),
    ("❖ K", "On-screen keyboard"),
    ("❖ V", "What you copied, and your favorites"),
    ("❖ A", "Airborne"),
    ("❖ L", "Lock the screen"),
];

fn keys(list: &[(&str, &str)]) -> Object {
    list.iter().fold(gtk::column(8), |all, (key, what)| {
        let key = at_top(text(key).class("heading")).size(130, -1).at_most(16);
        all.with(&gtk::row(12).with(&key).with(&at_top(note(what)).hexpand()))
    })
}

pub fn keyboard() -> Object {
    let device = Device::this();
    let (row_title, row_about, row_keys): (&str, &str, &[(&str, &str)]) = if device.is_surface() {
        ("Top row of the Type Cover", "With the light on Fn off. With it on they are F1 to F12. Tap Fn to switch.", &TOP_ROW)
    } else if device.is_elitebook() {
        ("Top row", "What the keys with a picture do", &TOP_ROW_HP)
    } else {
        ("Top row", "What the keys with a picture do", &TOP_ROW_PC)
    };
    let chosen = settings::brightness_step(&settings::load()).to_string();
    let steps = Pick::new(&[("2", "Small (2 %)"), ("5", "Normal (5 %)"), ("10", "Large (10 %)")], &chosen, |step| {
        settings::save("brightness_step", step.parse().unwrap_or(5.0));
    });
    let sizes = [("dock", "Across the screen"), ("split", "Split, for two thumbs"), ("float", "Floating"), ("micro", "Small")];
    let size = Pick::new(&sizes, settings::keyboard_size(&std::fs::read_to_string(ashlar_native::home(".config/keyboardpop/keyboardpop.conf")).unwrap_or_default()), |size| {
        spawn_shell(&format!("/usr/local/bin/keyboardpop {size}; /usr/local/bin/keyboardpop show"));
    });
    page()
        .with(&title("On-Screen Keyboard"))
        .with(&group(&[&line("Size", "The button beside its arrow changes it, too. A floating one is moved by its top bar.", &size.list)]))
        .with(&title("Keys"))
        .with(&group(&[
            &line("Brightness keys", "How far one press goes", &steps.list),
            &line_unfolds(row_title, row_about, &keys(row_keys)),
            &line_unfolds("Shortcuts", "With ❖, the Windows key", &keys(&SHORTCUTS)),
        ]))
}

// ---- Sound

/// Finds the speakers themselves (HW_ID), or the tuned output (EQ_ID), in what `wpctl status` prints.
const FIND_HARDWARE: &str = r#"HW_ID=$(wpctl status | awk '/Sinks:/{s=1;next} /Sources:|Filters:|Streams:|Video/{s=0} s && /Built-in Audio|ALC298/{for(i=1;i<=NF;i++) if($i ~ /^[0-9]+\.$/){sub(/\.$/,"",$i); print $i; exit}}')"#;
const FIND_TUNED: &str = r#"EQ_ID=$(wpctl status | awk '/ashlar_surface_eq/ && /Audio\/Sink/{for(i=1;i<=NF;i++) if($i ~ /^[0-9]+\.$/){sub(/\.$/,"",$i); print $i; exit}}')"#;
const FIND_VOLUME: &str = "VOL=$(wpctl get-volume @DEFAULT_AUDIO_SINK@ 2>/dev/null | awk '{print $2}')";

/// The switch for the tuned speakers of the Surface Go 2
pub fn studio_sound() -> Object {
    switch(settings::load().flag("speaker_dsp", true), |on| {
        settings::save("speaker_dsp", on);
        let use_it = |id: &str| format!(r#"if [[ -n "${id}" ]]; then wpctl set-default "${id}"; wpctl set-mute "${id}" 0; [[ -n "$VOL" ]] && wpctl set-volume "${id}" "$VOL"; fi"#);
        spawn_shell(&if on {
            let full = r#"[[ -n "$HW_ID" ]] && wpctl set-mute "$HW_ID" 0 && wpctl set-volume "$HW_ID" 1.0"#;
            format!("{FIND_VOLUME}; {FIND_HARDWARE}; {FIND_TUNED}; {full}; {}", use_it("EQ_ID"))
        } else {
            format!("{FIND_VOLUME}; {FIND_HARDWARE}; {}", use_it("HW_ID"))
        });
    })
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
        search: gtk::button("Search"),
        state: note(""),
        list: gtk::column(6),
        found: RefCell::default(),
    });
    let all = bluetooth.clone();
    app::on_click(bluetooth.search.clone(), move || all.search());
    let share = button("Open", || spawn(&["/usr/local/bin/localsend"]));
    let link = button("Open", || spawn(&["/usr/local/bin/ashlar-link-window"]));
    page()
        .with(&title("Wi-Fi"))
        .with(&gtk::column(0).class("group").with(&gtk::column(0).class("line").with(&list)))
        .with(&title("Other Devices"))
        .with(&group(&[
            &line("Bluetooth", "Connect headphones, a mouse or a controller", &bluetooth.search),
            &line("LocalSend", "Send files to phones and computers near you", &share),
            &line("Ashlar Link", "Use your other Ashlar computers from here", &link),
        ]))
        .with(&bluetooth.state)
        .with(&bluetooth.list)
}

// ---- Battery

pub fn power() -> Object {
    let battery = power::battery();
    let level = battery.percent.map_or("AC Power".into(), |percent| format!("{percent}% ({})", battery.state));
    let state = note("");
    let options = [("battery", "Battery Saver"), ("balanced", "Balanced"), ("performance", "Performance")];
    let read = || settings::power(&output(8, &["/usr/local/sbin/ashlar-power", "status"]).1).1;
    let shown = state.clone();
    let profiles = Pick::new(&options, &power::mode(), move |profile| {
        let shown = shown.clone();
        let change = move || {
            output(20, &["sudo", "/usr/local/sbin/ashlar-power", profile]);
            read()
        };
        gtk::in_background(change, move |state| shown.set_text(&state));
    });
    let shown = state.clone();
    gtk::in_background(read, move |state| shown.set_text(&state));
    let settings = settings::load();
    // Two lists for each line: on battery and plugged in
    let choose = |options: &[(&'static str, &str)], names: [(&'static str, &'static str); 2]| {
        names.map(|name| Pick::new(options, &rest::chosen(&settings, name), move |chosen| settings::save(name.0, chosen)))
    };
    let on_cover = rest::COVER.map(|(id, text, _)| (id, text));
    let [cover_battery, cover_plugged] = choose(&on_cover, rest::ON_COVER);
    let [off_battery, off_plugged] = choose(&rest::TIMES, rest::SCREEN_OFF);
    let [sleep_battery, sleep_plugged] = choose(&rest::TIMES, rest::SLEEP);
    let locks = switch(settings.flag(rest::LOCKS, true), |on| settings::save(rest::LOCKS, on));
    let kinds = [("instant", "Instant on"), ("deep", "Deep sleep")];
    let about = note("Instant on wakes at once. Deep sleep uses less battery and wakes more slowly.");
    let shown = about.clone();
    let kind = Pick::new(&kinds, power::sleep_kind(), move |kind| {
        let shown = shown.clone();
        gtk::in_background(move || output(100, &["sudo", "/usr/local/sbin/ashlar-power", "sleep-kind", kind]).0, move |done| {
            shown.set_text(if done { "Saved ✓  It counts from the next sleep on." } else { "Not changed." });
        });
    });
    // Only on devices that can do it
    let limit = ChargeLimit::of_this_device().map(|limit| {
        let about = note("80 % is easier on a battery that is mostly plugged in.");
        let shown = about.clone();
        let steps = [("80", "Stop at 80 %"), ("full", "Charge fully")];
        let pick = Pick::new(&steps, if limit.is_on() { "80" } else { "full" }, move |choice| {
            let shown = shown.clone();
            gtk::in_background(move || output(100, &["sudo", "/usr/local/bin/ashlar-ctl", "charge-limit", choice]).0, move |done| {
                shown.set_text(if done { "Saved ✓  The device remembers it, also when it is off." } else { "Not changed." });
            });
        });
        line_with("Charging", Some(&about), &pick.list)
    });
    let mode = line_with("Power mode", Some(&state), &profiles.list);
    let charge = fact("Charge", &note(&level));
    page()
        .with(&title("Battery"))
        .with(&group(&[&charge, &mode].into_iter().chain(&limit).collect::<Vec<_>>()))
        .with(&note("The mode changes by itself: Performance when plugged in, Balanced on battery, Battery Saver from 30 %."))
        .with(&title("When You Close the Cover"))
        .with(&group(&[&line("On battery", "", &cover_battery.list), &line("Plugged in", "", &cover_plugged.list)]))
        .with(&title("When Nobody Uses It"))
        .with(&group(&[
            &line("Screen off on battery", "", &off_battery.list),
            &line("Screen off plugged in", "", &off_plugged.list),
            &line("Sleep on battery", "", &sleep_battery.list),
            &line("Sleep plugged in", "", &sleep_plugged.list),
            &line("Lock it, too", "When the screen turns off or it goes to sleep by itself", &locks),
            &line_with("Kind of sleep", Some(&about), &kind.list),
        ]))
        .with(&note(
            "Videos keep the screen on, and music keeps the device awake. Downloads, backups and AIs stop while it sleeps.",
        ))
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
    let clipboard = switch(settings::load().flag(clipboard::ON, true), |on| settings::save(clipboard::ON, on));
    let enrolled = || face_file(my_uid()).exists();
    let says = |on: bool| if on { "Set up ✓  Look at the screen to unlock it." } else { "Unlocks the screen when you look at it" };
    let face = note(says(enrolled()));
    let shown = face.clone();
    let remove = button("Remove", move || {
        let shown = shown.clone();
        gtk::in_background(|| output(120, &["sudo", approve::PROGRAM, "face-remove"]), move |_| {
            shown.set_text(if face_file(my_uid()).exists() { "Your face was not removed." } else { "Removed" });
        });
    }).class("ends");
    let shown = face.clone();
    let test = button("Test", move || {
        shown.set_text("Look at the camera…");
        let shown = shown.clone();
        gtk::in_background(face::is_recognized, move |yes| shown.set_text(if yes { "Recognized ✓" } else { "Not recognized. Try again, or remove it and set it up again." }));
    });
    let enroll = button("Set Up", face::set_up);
    let faces = gtk::row(8).even().with(&test).with(&remove).with(&enroll);
    // It is set up and removed in windows of their own.
    let has_camera = ashlar_native::face::has_camera();
    let (shown, was) = (face.clone(), Cell::new(None));
    let look = move || {
        let on = enrolled();
        if was.replace(Some(on)) != Some(on) {
            test.show(on);
            remove.show(on);
            enroll.show(!on && has_camera);
            shown.set_text(if on || has_camera { says(on) } else { "Not with the camera of this device" });
        }
        true
    };
    look();
    gtk::every(2000, look);

    let is_set = Safe::default().is_set();
    let old = gtk::password_field("Current PIN");
    old.show(is_set);
    let pin = gtk::password_field(NEW_PIN);
    let state = note(if is_set { "Set ✓" } else { "None. Everybody can open the device." });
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
    let clear = button("Remove PIN", move || {
        if disk::is_encrypted() {
            shown.set_text("Not cleared: the encrypted drive opens by itself at the start, so without a PIN it is open to everybody.");
        } else {
            change(None);
        }
    }).class("ends");
    // The fields are only there when somebody wants to change it.
    let fields = gtk::folded();
    fields.set_folded(&gtk::column(10).margins(4, 14, 14).with(&old).with(&pin).with(&window::wrapping_row(8).wrap(&save).wrap(&clear)));
    clear.show(is_set && Person::all().len() == 1);
    let opened = fields.clone();
    let change = button(if is_set { "Change" } else { "Set PIN" }, move || opened.unfold(!opened.is_unfolded()));
    let (administrators, refresh) = administrators();
    let faces = line_with("Face", Some(&face), &faces);
    let pins = line_with("PIN", Some(&state), &change);
    let unlocking = if ashlar_native::finger::has_reader() {
        let (text, buttons) = finger::parts();
        group(&[&faces, &line_with("Finger", Some(&text), &buttons), &pins, &fields])
    } else {
        group(&[&faces, &pins, &fields])
    };
    page()
        .with(&title("Unlocking"))
        .with(&unlocking)
        .with(&note(
            "AshlarOS also asks for the PIN or your face before a program or an AI may change the system.",
        ))
        .with(&title("Clipboard"))
        .with(&group(&[&line("Keep what I copy", "Texts, pictures and files, for 30 days (❖ V). Not what a password manager marks as secret", &clipboard)]))
        .with(&administrators)
        .with(&protection(refresh))
}

/// Encryption, Secure Boot and the firewall
fn protection(rights_changed: impl Fn() + Clone + 'static) -> Object {
    let secure = match disk::secure_boot() {
        Some(true) => "On ✓  The device starts only signed systems.",
        Some(false) => "Off. The device starts any system.",
        None => "This device does not have it.",
    };
    let wall = note("…");
    let shown = wall.clone();
    let is_active = || output(5, &["systemctl", "is-active", "ashlar-firewall.service"]).0;
    gtk::in_background(is_active, move |on| {
        shown.set_text(if on { "On ✓  Other devices reach only what they need." } else { "OFF. Restart the device to switch it on." });
    });
    let part = gtk::column(12)
        .with(&title("Protection of This Device"))
        .with(&group(&[
            &fact("Drive", &note(disk::protection())),
            &fact("Secure Boot", &note(secure)),
            &fact("Firewall", &wall),
            &fact("Updates", &note(&last_update())),
        ]));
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
                "Write it down now, and keep it away from the device. It is not shown again, and the key before no longer works."
            } else {
                "No new key was made. The one you have still works."
            });
        });
    });
    let keyboard = if Device::this().is_surface() { "the Type Cover" } else { "the keyboard" };
    part.with(&note(&format!(
        "The recovery key opens the drive when the device asks for it at the start, for example after its firmware settings \
         were changed. You type it on {keyboard}.",
    )))
    .with(&window::wrapping_row(8).wrap(&make))
    .with(&key)
    .with(&state)
}

/// `ashlar-self-update` installs nothing that is not signed.
fn last_update() -> String {
    let time = std::fs::read_to_string("/var/lib/ashlar/signed-time").ok().and_then(|time| time.trim().parse().ok());
    let last = time.map(|time| clock::text_at(time, " The last one is from %B %-d, %Y.")).unwrap_or_default();
    format!("Signed ✓  Only versions signed by the maker are installed.{last}")
}

/// Which programs are administrator now, and a button that ends it. Also gives what looks again.
fn administrators() -> (Object, impl Fn() + Clone + 'static) {
    let (state, saved) = (note("…"), note(""));
    saved.show(false);
    let options = [
        ("0", "Ask every time"),
        ("5", "5 minutes"),
        ("15", "15 minutes"),
        ("60", "1 hour"),
        ("240", "4 hours"),
        ("lock", "Until I lock"),
        ("always", "Unlimited"),
    ];
    // The buttons and what looks again need each other.
    let look_again: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let (shown, after) = (saved.clone(), look_again.clone());
    let choices = Pick::new(&options, "", move |chosen| {
        let (shown, after) = (shown.clone(), after.clone());
        shown.show(true);
        shown.set_text("Enter your PIN in the window…");
        gtk::in_background(move || approve::ask(&format!("admin-for-{chosen}"), ""), move |answer| {
            shown.set_text(&answer.unwrap_or("Nothing was changed. Try again.".into()));
            // Also puts the mark back when it was refused
            if let Some(look) = &*after.borrow() {
                look();
            }
        });
    });
    let (times, stop) = (choices.list.clone(), gtk::button("End Now").class("ends"));
    let refresh = {
        let (state, stop) = (state.clone(), stop.clone());
        move || {
            let (state, choices, stop) = (state.clone(), choices.clone(), stop.clone());
            gtk::in_background(|| approve::ask("admin-state", ""), move |answer| {
                let word = |at: usize| answer.as_deref().and_then(|answer| answer.split_whitespace().nth(at)).unwrap_or_default();
                choices.mark(word(2));
                stop.show(word(0) != "0" || word(1) != "0");
                state.set_text(&answer.map_or("Could not find out.".into(), |answer| approve::state_text(&answer)));
            });
        }
    };
    refresh();
    look_again.replace(Some(Rc::new(refresh.clone())));
    let again = refresh.clone();
    app::on_click(stop.clone(), move || {
        let again = again.clone();
        gtk::in_background(|| approve::ask("admin-stop", ""), move |_| again());
    });
    let part = gtk::column(14)
        .with(&title("Administrator Rights"))
        .with(&group(&[
            &line("One approval lasts", "Changing this needs your PIN. All but Unlimited also end when you lock the screen.", &times),
            &line_with("Now", Some(&state), &stop),
        ]))
        .with(&saved)
        .with(&note(
            "Unlimited is a risk: every program or AI can then change everything without asking, also while it is locked.",
        ));
    // It may have changed whenever the page is shown again.
    let again = refresh.clone();
    part.on("map", move |_| {
        again();
        true
    });
    (part, refresh)
}

// ---- Apps

const AI: &str = "AI Apps";

/// The AI apps from the App Store that are installed: their name, what they do, and what opens them
fn ai_apps() -> Vec<[String; 3]> {
    let installed = Installed::read();
    let here = store::catalog().into_iter().filter(|item| item.text("category") == AI && store::backend(item) != "builtin");
    here.filter(|item| installed.has(item))
        .map(|item| {
            let about = item.text("desc").split(" · ").next().unwrap_or_default();
            [item.text("name"), about, if item.text("cmd").is_empty() { item.text("id") } else { item.text("cmd") }].map(String::from)
        })
        .collect()
}

/// One list for each kind of file, with the apps that can open it
fn default_apps() -> Object {
    let place = gtk::column(0);
    let shown: Rc<RefCell<(Vec<Choice>, Option<Object>)>> = Rc::default();
    let list = place.clone();
    let refresh = move || {
        let (list, shown) = (list.clone(), shown.clone());
        gtk::in_background(defaults::choices, move |found: Vec<Choice>| {
            let mut shown = shown.borrow_mut();
            if shown.0 == found {
                return;
            }
            if let Some(old) = shown.1.take() {
                list.take_out(&old);
            }
            let some = KINDS.iter().zip(&found).filter(|(_, choice)| !choice.apps.is_empty());
            let lines: Vec<Object> = some.map(|(kind, choice)| line(kind.name, "", &opener(kind, choice))).collect();
            let new = group(&lines.iter().collect::<Vec<_>>());
            list.clone().with(&new);
            shown.1 = Some(new);
            shown.0 = found;
        });
    };
    refresh();
    app::when_back(refresh);
    place
}

fn opener(kind: &'static Kind, choice: &Choice) -> Object {
    // Without a choice the list begins with a line that says so.
    let none = usize::from(choice.chosen.is_none());
    let names = choice.apps.iter().map(|app| app.title.clone());
    let names: Vec<String> = ["Not chosen".to_string()].into_iter().take(none).chain(names).collect();
    let list = gtk::choice(&names, choice.chosen.unwrap_or(0));
    let (picked, apps) = (list.clone(), choice.apps.clone());
    list.on("notify::selected", move |_| {
        if let Some(app) = picked.chosen().checked_sub(none).and_then(|i| apps.get(i)).cloned() {
            gtk::in_background(move || kind.choose(&app), |_| {});
        }
        true
    });
    list
}

/// The bar of one limit with its words, which change with the time
type Shown = (Limit, Object);

/// Saved order of AI limits in settings.json
fn load_limits_order() -> (String, Vec<String>) {
    let saved = settings::load();
    let sort = match saved.text("limits_sort") {
        limits::SORT_MANUAL => limits::SORT_MANUAL,
        _ => limits::SORT_RESET,
    };
    let order = saved
        .get("limits_order")
        .map(|list| {
            list.list()
                .iter()
                .filter_map(|item| match item {
                    Json::Text(text) => Some(text.clone()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    (sort.to_string(), order)
}

fn save_limits_order(order: &[String]) {
    let json = Json::List(order.iter().cloned().map(Json::Text).collect());
    settings::save("limits_order", json);
}

fn limit_line(app: &str, limit: &Limit, move_controls: Option<Object>) -> (Object, Object) {
    let (words, bar) = (note(""), gtk::meter());
    bar.set_meter(limit.used);
    let line = match move_controls {
        Some(controls) => {
            let heading = gtk::row(8).with(&text(&limit.name(app)).class("line-name").hexpand()).with(&controls);
            gtk::column(4).class("line").with(&heading).with(&words).with(&bar)
        }
        None => line_above(&limit.name(app), &words, &bar),
    };
    (line, words)
}

/// How much of each subscription is used, and when it starts again. The AIs are only asked while this can be seen.
fn ai_limits() -> Object {
    const ASK_AGAIN: i64 = 180;
    let place = gtk::column(0);
    let state = note("Asking your AI apps…");
    let (initial_sort, initial_order) = load_limits_order();
    let sort_mode = Rc::new(RefCell::new(initial_sort.clone()));
    let manual_order = Rc::new(RefCell::new(initial_order));
    let on_screen = Rc::new(Cell::new(false));
    // When they were asked, what they said, and what shows it
    let asked = Rc::new(Cell::new(0));
    let shown: Rc<RefCell<(Option<Vec<Account>>, Option<Object>, Vec<Shown>)>> = Rc::default();
    let write = |lines: &[Shown]| lines.iter().for_each(|(limit, words)| words.set_text(&limit.about(clock::seconds())));

    let draw: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let draw_fn: Rc<dyn Fn()> = {
        let (list, shown, sort_mode, manual_order, draw_ref) =
            (place.clone(), shown.clone(), sort_mode.clone(), manual_order.clone(), draw.clone());
        Rc::new(move || {
            let mut shown_mut = shown.borrow_mut();
            let Some(found) = shown_mut.0.clone() else { return };
            if let Some(old) = shown_mut.1.take() {
                list.take_out(&old);
            }
            let mode = sort_mode.borrow().clone();
            let order = manual_order.borrow().clone();
            let entries = limits::ordered(&found, &mode, &order);
            let keys: Vec<String> = entries.iter().map(|(app, limit)| limit.name(app)).collect();
            let count = entries.len();
            let is_manual = mode == limits::SORT_MANUAL;
            let (mut lines, mut texts) = (Vec::new(), Vec::new());
            for (index, (app, limit)) in entries.into_iter().enumerate() {
                let controls = is_manual.then(|| {
                    let up = gtk::icon_button("go-up-symbolic").class("flat").tooltip("Move up");
                    let down = gtk::icon_button("go-down-symbolic").class("flat").tooltip("Move down");
                    up.enable(index > 0);
                    down.enable(index + 1 < count);
                    let (keys_up, order_up, draw_up) = (keys.clone(), manual_order.clone(), draw_ref.clone());
                    let up = app::on_click(up, move || {
                        if index > 0 {
                            let mut next = keys_up.clone();
                            next.swap(index, index - 1);
                            save_limits_order(&next);
                            *order_up.borrow_mut() = next;
                            if let Some(redraw) = draw_up.borrow().as_ref().cloned() {
                                redraw();
                            }
                        }
                    });
                    let (keys_down, order_down, draw_down) = (keys.clone(), manual_order.clone(), draw_ref.clone());
                    let down = app::on_click(down, move || {
                        if index + 1 < keys_down.len() {
                            let mut next = keys_down.clone();
                            next.swap(index, index + 1);
                            save_limits_order(&next);
                            *order_down.borrow_mut() = next;
                            if let Some(redraw) = draw_down.borrow().as_ref().cloned() {
                                redraw();
                            }
                        }
                    });
                    gtk::row(2).with(&up).with(&down)
                });
                let (line, words) = limit_line(app, limit, controls);
                lines.push(line);
                texts.push((limit.clone(), words));
            }
            for account in &found {
                if account.limits.is_none() {
                    lines.push(fact(account.app, &note("It did not say. Open it and type /usage. You may have to sign in there first.")));
                }
            }
            write(&texts);
            if !lines.is_empty() {
                let new = group(&lines.iter().collect::<Vec<_>>());
                list.clone().with(&new);
                shown_mut.1 = Some(new);
            }
            shown_mut.2 = texts;
        })
    };
    *draw.borrow_mut() = Some(draw_fn.clone());

    let pick_sort = sort_mode.clone();
    let pick_order = manual_order.clone();
    let pick_shown = shown.clone();
    let pick_draw = draw_fn.clone();
    let order_pick = Pick::new(
        &[(limits::SORT_RESET, "Soonest reset"), (limits::SORT_MANUAL, "Manual")],
        &initial_sort,
        move |chosen| {
            settings::save("limits_sort", chosen);
            *pick_sort.borrow_mut() = chosen.to_string();
            if chosen == limits::SORT_MANUAL && pick_order.borrow().is_empty() {
                if let Some(found) = pick_shown.borrow().0.as_ref() {
                    let seed: Vec<String> = limits::ordered(found, limits::SORT_RESET, &[])
                        .into_iter()
                        .map(|(app, limit)| limit.name(app))
                        .collect();
                    save_limits_order(&seed);
                    *pick_order.borrow_mut() = seed;
                }
            }
            pick_draw();
        },
    );
    let header = gtk::row(12).with(&title("Your Limits").hexpand()).with(&order_pick.list.clone().valign(Align::Center));
    let whole = gtk::column(14).with(&header).with(&state).with(&place);

    let seen = on_screen.clone();
    let refresh = Rc::new(move || {
        if !seen.get() {
            return;
        }
        write(&shown.borrow().2);
        if (0..ASK_AGAIN).contains(&(clock::seconds() - asked.get())) {
            return;
        }
        asked.set(clock::seconds());
        let (state, shown, draw_fn) = (state.clone(), shown.clone(), draw_fn.clone());
        gtk::in_background(limits::ask, move |found: Vec<Account>| {
            state.set_text(match found.is_empty() {
                true => "Claude, Antigravity and Grok show here how much is used once they are installed.",
                false => "Your use on all devices counts. Looking here uses nothing.",
            });
            if shown.borrow().0.as_ref() == Some(&found) {
                return;
            }
            shown.borrow_mut().0 = Some(found);
            draw_fn();
        });
    });
    let (seen, again) = (on_screen.clone(), refresh.clone());
    place.on("map", move |_| {
        seen.set(true);
        again();
        true
    });
    place.on("unmap", move |_| {
        on_screen.set(false);
        true
    });
    let again = refresh.clone();
    app::when_back(move || again());
    gtk::every(60_000, move || {
        refresh();
        true
    });
    whole
}

pub fn apps() -> Object {
    let open_store = button("Open", || spawn(&["/usr/local/bin/ashlar-store"]));
    let airborne = button("Open", || spawn(&["/usr/local/bin/airborne-voice", "open"]));
    let more = button("Get More", || spawn(&["/usr/local/bin/ashlar-store", "--category", AI]));
    let (place, state) = (gtk::column(0), note("Looking for your AI apps…"));
    let shown: Rc<RefCell<(Vec<[String; 3]>, Option<Object>)>> = Rc::default();
    let (list, says) = (place.clone(), state.clone());
    let refresh = move || {
        let (list, says, shown) = (list.clone(), says.clone(), shown.clone());
        gtk::in_background(ai_apps, move |found: Vec<[String; 3]>| {
            says.set_text(match found.is_empty() {
                true => "You have none yet. Get one from the App Store.",
                false => "An app asks you to sign in only when it needs to. To use another account, sign out in the app itself.",
            });
            let mut shown = shown.borrow_mut();
            if shown.0 == found {
                return;
            }
            if let Some(old) = shown.1.take() {
                list.take_out(&old);
            }
            let lines: Vec<Object> = found
                .iter()
                .map(|[name, about, command]| {
                    let command = command.clone();
                    line(name, about, &button("Open", move || spawn_shell(&command)))
                })
                .collect();
            if !lines.is_empty() {
                let new = group(&lines.iter().collect::<Vec<_>>());
                list.clone().with(&new);
                shown.1 = Some(new);
            }
            shown.0 = found;
        });
    };
    refresh();
    app::when_back(refresh);
    page()
        .with(&title("Apps"))
        .with(&group(&[&line("Ashlar App Store", "Get, update and remove apps and games", &open_store)]))
        .with(&title("Default Apps"))
        .with(&default_apps())
        .with(&title("AI"))
        .with(&group(&[
            &line("Airborne", "Talk to your device", &airborne),
            &line("AI apps", "Install or remove them in the App Store", &more),
        ]))
        .with(&title("Your AI Apps"))
        .with(&state)
        .with(&place)
        .with(&ai_limits())
}

// ---- System

/// Its line, and what it says after a change
fn time_zone() -> (Object, Object) {
    let mut zones = settings::time_zones();
    let link = std::fs::read_link("/etc/localtime").unwrap_or_default().to_string_lossy().into_owned();
    let current = link.split_once("zoneinfo/").map_or("UTC", |(_, zone)| zone).to_string();
    let chosen = zones.iter().position(|zone| *zone == current).unwrap_or_else(|| {
        zones.insert(0, current);
        0
    });
    let (list, state) = (gtk::choice(&zones, chosen).searchable(), note(""));
    let (picked, shown) = (list.clone(), state.clone());
    list.on("notify::selected", move |_| {
        let Some(zone) = zones.get(picked.chosen()).cloned() else { return true };
        let shown = shown.clone();
        let work = move || {
            let worked = output(20, &["sudo", "/usr/local/sbin/ashlar-timesync", "set-tz", &zone]).0;
            output(5, &["sudo", "touch", "/var/lib/ashlar/timezone-set"]);
            if worked { format!("Time zone set to {zone}.") } else { "Could not change the time zone.".into() }
        };
        gtk::in_background(work, move |result: String| {
            shown.show(true);
            shown.set_text(&result);
        });
        true
    });
    state.show(false);
    (line("Time zone", "", &list), state)
}

fn support() -> Object {
    let open = button("Buy Me a Coffee", || spawn_shell(&format!("/usr/local/bin/ashlar-browser {SUPPORT} || xdg-open {SUPPORT}")));
    line("Made by Wilson Samiano", "If AshlarOS helps you, you can support the work.", &open)
}

pub fn system() -> Object {
    let version = std::fs::read_to_string("/etc/ashlar-version").unwrap_or("dev".into());
    let memory = ashlar_native::used_memory().zip(ashlar_native::whole_memory());
    let (zone, zone_state) = time_zone();
    let memory = memory.map_or("Unknown".into(), |(used, all)| format!("{used} MB / {all} MB used"));
    page()
        .with(&title("Updates"))
        .with(&updates::part())
        .with(&title("This Device"))
        .with(&group(&[&fact("AshlarOS", &note(&format!("{} on {}", version.trim(), Device::this().name()))), &fact("Memory", &note(&memory)), &zone]))
        .with(&zone_state)
        .with(&changes::part())
        .with(&title("Support"))
        .with(&group(&[&support()]))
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
