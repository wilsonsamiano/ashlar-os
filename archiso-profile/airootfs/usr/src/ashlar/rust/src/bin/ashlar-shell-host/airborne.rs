//! Airborne, the voice assistant. Tap the microphone and speak, or type. Simple requests are done at once, others
//! by the AI that is chosen here. It listens all the time only with Hands-free, and then acts on a TV too.
//! What it knows is in the library, airborne.rs, and the programs it uses are in voice.rs.

use crate::gtk::{self, Align, Object, Screen, Style};
use crate::voice::{self, Event, Events, Work};
use ashlar_native::airborne::{self as air, AGENTS, Line};
use ashlar_native::{quote_word, screen_locked, spawn_shell};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::{Rc, Weak};

const ESCAPE: u32 = 0xff1b;
const ICON: &str = "/usr/share/ashlar/icons/app-airborne.svg";
const INVITATION: &str = "Tap 🎙 and speak, or type below.";
const LOCKED: &str = "Not listening while the tablet is locked.";
const SHOWN_LINES: usize = 12;
const ABOVE_TASKBAR: i32 = 48;
/// Airborne itself, for what needs no AI
const ITSELF: &str = "airborne";

#[derive(Clone, Copy, PartialEq)]
enum State {
    Ready,
    Listening,
    /// Understanding, asking an AI, or setting up
    Busy,
    Speaking,
}

pub struct Airborne {
    me: Weak<Airborne>,
    window: Object,
    agents: Object,
    text: Object,
    meter: Object,
    status: Object,
    set_up: Object,
    microphone: Object,
    field: Object,
    hands_free: Object,
    aloud: Object,
    state: Cell<State>,
    /// The tablet is locked. Nobody can give orders to it then.
    locked: Cell<bool>,
    events: Events,
    /// What is being done, and its number
    work: RefCell<Option<Work>>,
    turn: Cell<u32>,
    said: RefCell<Vec<Line>>,
    /// Who is answering, and the answer as far as it has come
    answer: RefCell<Option<Line>>,
    on_closed: Box<dyn Fn()>,
}

thread_local!(static STYLE: Style = {
    let style = Style::new(801); // Above the theme's style for buttons
    style.load(include_str!("airborne.css"));
    style
});

impl Screen for Airborne {
    fn me(&self) -> &Weak<Airborne> {
        &self.me
    }
}

impl Airborne {
    /// None when the system has no more room for its events.
    pub fn open(on_closed: impl Fn() + 'static) -> Option<Rc<Airborne>> {
        STYLE.with(|_| ());
        let settings = air::settings();
        let installed = |agent: &str| air::find_program(agent).is_some();
        let names: Vec<_> = AGENTS.iter().map(|(agent, name, _)| format!("{name}{}", if installed(agent) { "" } else { " (install)" })).collect();
        let wanted = AGENTS.iter().position(|(agent, ..)| *agent == settings.text("voice_agent")).unwrap_or(0);
        let first = AGENTS.iter().position(|(agent, ..)| installed(agent)).unwrap_or(wanted);
        let chosen = if installed(AGENTS[wanted].0) { wanted } else { first };
        let me: Rc<RefCell<Weak<Airborne>>> = Rc::default();
        let receiver = me.clone();
        let events = gtk::line(move |(turn, event)| {
            let Some(screen) = receiver.borrow().upgrade() else { return false };
            if turn == screen.turn.get() {
                screen.on_event(event);
            }
            true
        });
        let events = events.inspect_err(|error| eprintln!("Airborne: {error}")).ok()?;
        let set_up = if air::understands_speech() { "⬇ Understand speech faster (44 MB download, once)" } else { "⬇ Set up voice (140 MB download, once)" };
        let screen = Rc::new_cyclic(|me| Airborne {
            me: me.clone(),
            window: gtk::corner_window("Airborne AI", "airborne-voice", ABOVE_TASKBAR, 16).class("sd-card"),
            agents: gtk::choice(&names, chosen),
            text: gtk::text_view().class("sd-text"),
            meter: gtk::meter().class("sd-meter"),
            status: gtk::label("").class("sd-status").cut_off().says(),
            set_up: gtk::button(set_up).class("sd-btn"),
            microphone: gtk::button("🎙").class("sd-mic").valign(Align::Center),
            field: gtk::text_field("Speak naturally or type here…").hexpand(),
            hands_free: gtk::check_box("Hands-free", settings.flag("voice_hands_free", false)),
            aloud: gtk::check_box("Speak replies", settings.flag("voice_speak_replies", true)),
            state: Cell::new(State::Ready),
            locked: Cell::new(false),
            events,
            work: RefCell::default(),
            turn: Cell::new(0),
            said: RefCell::new(air::history(SHOWN_LINES)),
            answer: RefCell::default(),
            on_closed: Box::new(on_closed),
        });
        me.replace(Rc::downgrade(&screen));
        screen.build();
        screen.set_up.show(!(air::understands_speech() && air::has_fast_model()));
        screen.rest(&format!("Ready. {INVITATION}"));
        screen.window.present();
        screen.every(500, Airborne::follow_lock);
        screen.later(1, |screen| {
            screen.show_text();
            if air::understands_speech() {
                screen.listen_again();
            }
        });
        Some(screen)
    }

    fn build(&self) {
        let keys = gtk::key_controller();
        keys.on("key-pressed", {
            let me = self.me.clone();
            move |values| {
                let escape = values[1].uint() == ESCAPE;
                if let Some(screen) = me.upgrade().filter(|_| escape) {
                    (screen.on_closed)();
                }
                escape
            }
        });
        self.window.add_controller(keys);

        let button = |text: &str, call: fn(&Airborne)| {
            let button = gtk::button(text).class("sd-btn");
            self.on_click(&button, call);
            button
        };
        let mut head = gtk::row(8);
        if Path::new(ICON).exists() {
            head = head.with(&gtk::icon_or(ICON, 24, "🎙"));
        }
        let head = head.with(&gtk::label("Airborne Voice AI").class("sd-title").left().hexpand());
        let head = head.with(&self.agents).with(&button("✕", |screen| (screen.on_closed)()).class("ends"));
        let log = gtk::scroller(&self.text, false).class("sd-log").vexpand();
        log.on_new_height(self.handler(|screen, _| screen.text.show_end()));
        let send = button("Send", Airborne::send_typed);
        let controls = gtk::row(10).with(&self.microphone).with(&self.field).with(&send);
        let clear = button("Clear", Airborne::clear);
        let agents = button("Agents", |_| spawn_shell("/usr/local/bin/ashlar-settings --apps"));
        let foot = gtk::row(10).with(&self.hands_free).with(&self.aloud).with(&gtk::row(0).hexpand()).with(&clear).with(&agents);
        let all = gtk::column(10).size(450, 360).margins(14, 16, 14);
        let all = all.with(&head).with(&log).with(&self.meter).with(&self.status).with(&self.set_up).with(&controls).with(&foot);
        self.window.set_child(&all);

        self.on_click(&self.microphone, Airborne::tap_microphone);
        self.on_click(&self.set_up, |screen| {
            screen.begin(State::Busy, "Setting up voice…", |tell| voice::set_up(tell));
        });
        self.field.on("activate", self.handler(|screen, _| screen.send_typed()));
        self.agents.on("notify::selected", self.handler(|screen, _| air::change_setting("voice_agent", screen.agent().0.into())));
        self.aloud.on("toggled", self.handler(|screen, _| air::change_setting("voice_speak_replies", screen.aloud.is_checked().into())));
        self.hands_free.on("toggled", self.handler(|screen, _| {
            air::change_setting("voice_hands_free", screen.hands_free.is_checked().into());
            match screen.state.get() {
                State::Ready => screen.listen_again(),
                State::Listening if !screen.hands_free.is_checked() => screen.rest("Hands-free paused. Tap 🎙 to talk."),
                _ => {}
            }
        }));
    }

    fn agent(&self) -> (&'static str, &'static str, &'static [&'static str]) {
        AGENTS[self.agents.chosen().min(AGENTS.len() - 1)]
    }

    // ---- What it is doing

    /// Starts something, in place of what was being done.
    fn begin(&self, state: State, status: &str, work: impl FnOnce(Box<dyn Fn(Event) + Send>) -> Work) {
        self.rest(status);
        self.show_state(state);
        let (turn, events) = (self.turn.get(), self.events.clone());
        self.work.replace(Some(work(Box::new(move |event| events.send((turn, event))))));
    }

    /// Stops what is being done.
    fn rest(&self, status: &str) {
        self.turn.set(self.turn.get() + 1);
        self.work.replace(None);
        if let Some(answer) = self.answer.take().filter(|answer| !answer.text.is_empty()) {
            self.keep(answer); // It was interrupted.
        }
        self.show_state(State::Ready);
        self.status.set_text(status);
    }

    fn show_state(&self, state: State) {
        self.state.set(state);
        self.meter.set_meter(0.0);
        self.microphone.set_class("sd-mic-live", state == State::Listening);
        self.microphone.set_class("sd-mic-speaking", state == State::Speaking);
        self.microphone.set_button_text(match state {
            State::Listening => "⏹",
            State::Speaking => "🔊",
            State::Ready | State::Busy => "🎙",
        });
        self.set_up.enable(state != State::Busy);
    }

    fn on_event(&self, event: Event) {
        match event {
            Event::Level(level) => self.meter.set_meter(level),
            Event::Hearing => self.status.set_text("Hearing you…"),
            Event::Understanding => {
                self.show_state(State::Busy);
                self.status.set_text("Understanding…");
            }
            Event::Heard(_) if screen_locked() => self.rest(LOCKED),
            Event::Heard(request) => self.run(&request),
            Event::NothingHeard => self.rest(&format!("Heard nothing. {INVITATION}")),
            Event::NotUnderstood => {
                self.rest("Didn't catch that. Tap 🎙 to try again.");
                self.listen_again();
            }
            Event::Problem(problem) => self.rest(&problem),
            Event::Step(step) => self.status.set_text(&step),
            Event::Answer(text) => {
                if let Some(answer) = self.answer.borrow_mut().as_mut() {
                    answer.text = text;
                }
                self.show_text();
            }
            Event::Answered(text) => {
                if let Some(answer) = self.answer.take() {
                    self.keep(Line { text, ..answer });
                }
            }
            Event::Speaking => {
                self.show_state(State::Speaking);
                self.status.set_text("Speaking… tap 🔊 to interrupt");
            }
            Event::Finished => {
                self.set_up.show(!(air::understands_speech() && air::has_fast_model()));
                self.rest("Ready. Tap 🎙 to talk.");
                self.listen_again();
            }
        }
    }

    // ---- Listening

    fn listen(&self) {
        if screen_locked() {
            return self.rest(LOCKED); // follow_lock goes on when it is unlocked.
        }
        if !air::understands_speech() {
            return self.rest("Tap Set up voice first, or type below.");
        }
        let patient = self.hands_free.is_checked();
        self.begin(State::Listening, "Listening… speak naturally (sends when you pause)", |tell| voice::listen(patient, tell));
    }

    /// With Hands-free it does not need a tap.
    fn listen_again(&self) {
        if self.hands_free.is_checked() {
            self.listen();
        }
    }

    fn follow_lock(&self) {
        let locked = screen_locked();
        if self.locked.replace(locked) != locked {
            match self.state.get() {
                State::Listening if locked => self.rest(LOCKED),
                State::Ready if !locked => {
                    self.status.set_text("Ready. Tap 🎙 to talk.");
                    self.listen_again();
                }
                _ => {}
            }
        }
    }

    fn tap_microphone(&self) {
        match self.state.get() {
            State::Ready | State::Speaking => self.listen(),
            State::Listening => {
                if let Some(work) = self.work.borrow().as_ref() {
                    work.send_now();
                }
            }
            State::Busy => {}
        }
    }

    // ---- Requests

    fn send_typed(&self) {
        let request = self.field.typed().trim().to_string();
        if !request.is_empty() && self.state.get() != State::Busy {
            self.field.type_in("");
            self.run(&request);
        }
    }

    fn run(&self, request: &str) {
        let aloud = self.aloud.is_checked();
        let settings = air::settings();
        let mode = if settings.text("color_mode") == "day" { "day" } else { "night" };
        if let Some(done) = air::instant(request, mode) {
            spawn_shell(&done.command);
            self.keep(Line { text: request.into(), agent: None });
            self.keep(Line { text: done.reply.clone(), agent: Some(ITSELF.into()) });
            if aloud {
                self.begin(State::Speaking, "", |tell| voice::say(done.reply, tell));
            } else {
                self.on_event(Event::Finished);
            }
            return;
        }

        let (agent, name, words) = self.agent();
        if air::find_program(agent).is_none() {
            self.rest(&format!("Opening a terminal to install or sign in to {name}…"));
            self.field.type_in(request);
            return spawn_shell(&format!("ashlar-terminal -e bash -lc {}", quote_word(&format!("ashlar-agents signin {} || exec bash", quote_word(agent)))));
        }
        let before = self.said.borrow().clone();
        self.keep(Line { text: request.into(), agent: None });
        let request = request.to_string();
        self.begin(State::Busy, &format!("Working on it ({name})…"), |tell| voice::ask(agent, words, request, before, aloud, tell));
        self.answer.replace(Some(Line { text: String::new(), agent: Some(agent.into()) }));
    }

    // ---- The conversation

    fn keep(&self, line: Line) {
        if let Err(error) = air::remember(&line) {
            eprintln!("Airborne's conversation: {error}");
        }
        let mut said = self.said.borrow_mut();
        said.push(line);
        let old = said.len().saturating_sub(SHOWN_LINES);
        said.drain(..old);
        drop(said);
        self.show_text();
    }

    fn show_text(&self) {
        let (said, answer) = (self.said.borrow(), self.answer.borrow());
        let lines = said.iter().chain(answer.iter().filter(|answer| !answer.text.is_empty()));
        let lines: Vec<_> = lines.map(|line| match &line.agent {
            Some(agent) if agent != ITSELF => format!("Airborne ({agent}): {}", line.text),
            Some(_) => format!("Airborne: {}", line.text),
            None => format!("You: {}", line.text),
        }).collect();
        self.text.show_end_of(&if lines.is_empty() { INVITATION.into() } else { lines.join("\n\n") });
    }

    fn clear(&self) {
        self.answer.replace(None);
        if self.state.get() != State::Listening {
            self.rest("");
        }
        air::forget();
        self.said.borrow_mut().clear();
        self.show_text();
        self.status.set_text("Conversation cleared.");
    }
}

impl Drop for Airborne {
    fn drop(&mut self) {
        self.window.destroy();
    }
}
