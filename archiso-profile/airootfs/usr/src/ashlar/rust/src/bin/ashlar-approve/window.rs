//! The window that asks. It gets five lines on its input: the title, who asks, for what, a note, and "face" if a face
//! is known. Every further line is shown. It prints `pin <digits>`, `face` or `no`, and ends with its input.

use crate::gtk::{self, Align, Layer, Object, Screen};
use ashlar_native::lock::{Entry, digit};
use std::cell::RefCell;
use std::io::{BufRead, Read};
use std::process::ExitCode;
use std::rc::{Rc, Weak};

struct Ask {
    me: Weak<Self>,
    entry: RefCell<Entry>,
    state: Object,
}

impl Screen for Ask {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

const HINT: &str = "Enter your PIN";

impl Ask {
    fn press(&self, key: &str) {
        match key {
            "✓" => {
                let entered = self.entry.borrow_mut().take();
                if !entered.is_empty() {
                    self.state.set_text("Checking…");
                    println!("pin {entered}");
                }
                return;
            }
            "⌫" => self.entry.borrow_mut().remove_last(),
            digit => digit.chars().for_each(|digit| self.entry.borrow_mut().add(digit)),
        }
        let dots = self.entry.borrow().dots();
        self.state.set_text(if dots.is_empty() { HINT } else { &dots });
    }

    fn on_key(&self, key: u32) {
        match key {
            0xff0d | 0xff8d => self.press("✓"),
            0xff08 => self.press("⌫"),
            0xff1b => println!("no"),
            key => {
                if let Some(digit) = digit(key) {
                    self.press(digit.encode_utf8(&mut [0; 4]));
                }
            }
        }
    }
}

pub fn run() -> ExitCode {
    let mut input = std::io::stdin().lock();
    let mut line = || {
        let mut text = String::new();
        // Byte by byte, so that nothing of the next lines is lost
        while !text.ends_with('\n') && input.by_ref().take(1).read_line(&mut text).is_ok_and(|size| size > 0) {}
        text.trim_end().to_string()
    };
    let [title, asked_by, command, note, face] = [line(), line(), line(), line(), line()];
    drop(input);
    if !gtk::start() {
        return ExitCode::FAILURE;
    }
    gtk::Style::new(800).load(include_str!("style.css"));
    let ask = Rc::new_cyclic(|me| Ask { me: me.clone(), entry: RefCell::default(), state: gtk::label(HINT).class("ask-dots") });

    let mut card = gtk::column(10).class("ask-card").centered()
        .with(&gtk::label(&title).class("ask-title"))
        .with(&gtk::label(&asked_by).class("ask-by"));
    if !command.is_empty() {
        card = card.with(&gtk::label(&command).class("ask-command").wrapped().at_most(60));
    }
    card = card.with(&gtk::label(&note).class("ask-note").wrapped().at_most(60)).with(&ask.state);
    for keys in [["1", "2", "3"], ["4", "5", "6"], ["7", "8", "9"], ["⌫", "0", "✓"]] {
        let mut row = gtk::row(10).even().halign(Align::Center);
        for key in keys {
            let button = gtk::button(key).class("ask-key");
            ask.on_click(&button, move |ask| ask.press(key));
            row = row.with(&button);
        }
        card = card.with(&row);
    }
    let mut others = gtk::row(10).halign(Align::Center);
    let no = gtk::button("Don't allow").class("ask-other");
    ask.on_click(&no, |_| println!("no"));
    others = others.with(&no);
    if face == "face" {
        let button = gtk::button("👁 Use my face").class("ask-other");
        ask.on_click(&button, |_| println!("face"));
        others = others.with(&button);
    }
    let window = gtk::screen_window("Administrator", "ashlar-approve", Layer::Overlay);
    window.set_class("ask-back", true);
    let keys = gtk::key_controller();
    keys.on("key-pressed", ask.handler(|ask, values| ask.on_key(values[1].uint())));
    window.add_controller(keys);
    window.set_child(&card.with(&others));
    window.present();

    let shown = ask.clone();
    gtk::on_readable(0, move || {
        let mut text = [0; 1000];
        match std::io::stdin().read(&mut text) {
            Ok(size @ 1..) => {
                let text = String::from_utf8_lossy(&text[..size]).into_owned();
                shown.state.set_text(text.lines().last().unwrap_or_default());
                true
            }
            _ => std::process::exit(0),
        }
    });
    gtk::run_main_loop();
    ExitCode::SUCCESS
}
