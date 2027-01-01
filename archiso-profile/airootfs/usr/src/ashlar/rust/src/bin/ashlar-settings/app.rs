//! What Settings and the App Store share: one window per program, the theme, and the parts their pages are made of

use crate::gtk::{self, Align, Object, Style, app};
use ashlar_native::{home, runtime_dir, settings, spawn, tell_shell};
use std::cell::Cell;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::rc::Rc;
use std::time::Duration;

/// The line to a program that runs already. It belongs to this session, and goes away with the program.
fn line_to(id: &str) -> std::io::Result<SocketAddr> {
    SocketAddr::from_abstract_name(format!("{id} {}", runtime_dir().display()))
}

/// Starts the program with this id, or tells the one that runs already what was asked for. None when that was done.
pub fn only_one(id: &str, asked: &[String]) -> Option<UnixListener> {
    let line = line_to(id).ok()?;
    for _ in 0..3 {
        if let Ok(listener) = UnixListener::bind_addr(&line) {
            return Some(listener);
        }
        // It may be ending right now. Then the next try starts this one.
        if let Ok(mut other) = UnixStream::connect_addr(&line) {
            let _ = other.write_all(asked.join("\n").as_bytes());
            return None;
        }
    }
    None
}

/// Calls the function with what is asked for when the program is started again.
pub fn when_asked(listener: UnixListener, call: impl Fn(Vec<String>) + 'static) {
    let _ = listener.set_nonblocking(true);
    gtk::on_readable(listener.as_raw_fd(), move || {
        if let Ok((mut other, _)) = listener.accept() {
            let _ = other.set_nonblocking(false);
            let _ = other.set_read_timeout(Some(Duration::from_millis(300)));
            let mut asked = String::new();
            let _ = other.read_to_string(&mut asked);
            call(asked.lines().map(str::to_string).collect());
        }
        true
    });
}

/// Raises the window of the program above others, and out from behind Tile Home.
pub fn bring_forward(id: &'static str) {
    std::thread::spawn(move || {
        tell_shell("home", "close");
        spawn(&["/usr/local/bin/ashlar-toplevel", "activate", id]);
    });
}

/// Shows the chosen theme, day or night, also when it changes in the meantime.
pub fn follow_theme() {
    fn load(style: &Style) {
        // GTK reads gtk.css only at startup, so a newer one goes on top of it.
        let css = home(".config/gtk-4.0/gtk.css");
        if css.is_file() {
            style.load_file(&css);
        }
        app::set_dark(settings::is_night());
    }
    let style = Rc::new(Style::new(801));
    load(&style);
    let planned = Rc::new(Cell::new(false));
    let watching = app::watch(&home(".config/gtk-4.0/gtk.css"), move || {
        // A change is told in several steps.
        if !planned.replace(true) {
            let (style, planned) = (style.clone(), planned.clone());
            gtk::once_after(60, move || {
                planned.set(false);
                load(&style);
            });
        }
    });
    std::mem::forget(watching); // for as long as the program runs
}

thread_local! {
    /// What must not be stopped halfway, such as an update
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static CLOSED: Cell<bool> = const { Cell::new(false) };
}

/// While it is busy, the program goes on without its window when that is closed. Opened again, the window is back.
pub fn set_busy(busy: bool) {
    BUSY.set(busy);
    if !busy && CLOSED.get() {
        std::process::exit(0);
    }
}

/// Closes the window, and ends the program unless it is busy.
pub fn close(window: &Object) {
    if !BUSY.get() {
        std::process::exit(0);
    }
    CLOSED.set(true);
    window.show(false);
}

/// Ends the program when its window is closed.
pub fn ends_with(window: &Object) {
    let hidden = window.clone();
    window.on("close-request", move |_| {
        close(&hidden);
        true
    });
}

/// Shows the window, also after it was closed while the program was busy.
pub fn show(window: &Object) {
    CLOSED.set(false);
    window.show(true);
    window.present();
}

// ---- Parts of a page

pub fn title(text: &str) -> Object {
    gtk::label(text).class("title-2").left().anywhere()
}

/// An explanation
pub fn note(text: &str) -> Object {
    gtk::label(text).class("dim-label").left().anywhere().says()
}

pub fn text(text: &str) -> Object {
    gtk::label(text).left().anywhere().says()
}

pub fn button(text: &str, call: impl Fn() + 'static) -> Object {
    on_click(gtk::button(text), call)
}

/// The button of a page that is used the most
pub fn main_button(text: &str, call: impl Fn() + 'static) -> Object {
    button(text, call).class("suggested-action")
}

pub fn on_click(button: Object, call: impl Fn() + 'static) -> Object {
    button.on("clicked", move |_| {
        call();
        true
    });
    button
}

/// Settings that belong together, one line for each
pub fn group(lines: &[&Object]) -> Object {
    lines.iter().fold(gtk::column(0).class("group"), |group, line| group.with(line))
}

thread_local! {
    static WINDOW: std::cell::RefCell<Option<Object>> = const { std::cell::RefCell::new(None) };
    static BACK: std::cell::RefCell<Vec<Rc<dyn Fn()>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Keeps the window, for the pages that ask something in one of their own.
pub fn keep_window(window: &Object) {
    WINDOW.set(Some(window.clone()));
}

pub fn window() -> Option<Object> {
    WINDOW.with_borrow(Clone::clone)
}

/// Calls the function each time the user comes back to the window, as something may have changed in the meantime.
pub fn when_back(call: impl Fn() + 'static) {
    BACK.with_borrow_mut(|calls| calls.push(Rc::new(call)));
}

pub fn is_back() {
    let calls = BACK.with_borrow(Vec::clone);
    calls.iter().for_each(|call| call());
}

/// One setting: its name, a few words about it, and what changes it on the right
pub fn line(name: &str, about: &str, control: &Object) -> Object {
    line_with(name, (!about.is_empty()).then(|| note(about)).as_ref(), control)
}

/// The same with words that change
pub fn line_with(name: &str, about: Option<&Object>, control: &Object) -> Object {
    let words = gtk::column(2).hexpand().valign(Align::Center).with(&text(name).class("line-name"));
    let words = match about {
        Some(about) => words.with(about),
        None => words,
    };
    gtk::row(14).class("line").with(&words).with(&control.clone().class("ctl").valign(Align::Center))
}

/// A line whose button shows more below it. The page stays short for everybody who does not need that.
pub fn line_unfolds(name: &str, about: &str, more: &Object) -> Object {
    let place = gtk::folded();
    place.set_folded(&gtk::column(0).class("folded").with(more));
    let show = gtk::button("Show");
    let (button, folded) = (show.clone(), place.clone());
    let show = on_click(show, move || {
        folded.unfold(!folded.is_unfolded());
        button.set_button_text(if folded.is_unfolded() { "Hide" } else { "Show" });
    });
    gtk::column(0).with(&line(name, about, &show)).with(&place)
}

/// Something to know, without anything to change
pub fn fact(name: &str, about: &Object) -> Object {
    gtk::column(2).class("line").with(&text(name).class("line-name")).with(about)
}

/// The same with something wide, like a slider, below the words: next to them it leaves them no room in a narrow window
pub fn line_above(name: &str, about: &Object, control: &Object) -> Object {
    gtk::column(4).class("line").with(&text(name).class("line-name")).with(about).with(control)
}

/// A switch that calls the function when the user turns it
pub fn switch(on: bool, call: impl Fn(bool) + 'static) -> Object {
    let switch = gtk::switch(on);
    let turned = switch.clone();
    switch.on("notify::active", move |_| {
        call(turned.is_switched_on());
        true
    });
    switch
}

/// A list of which one is chosen
pub struct Pick {
    pub list: Object,
    ids: Vec<&'static str>,
    /// While the program itself chooses
    quiet: Cell<bool>,
}

impl Pick {
    pub fn new(options: &[(&'static str, &str)], chosen: &str, call: impl Fn(&'static str) + 'static) -> Rc<Pick> {
        let texts: Vec<String> = options.iter().map(|(_, text)| text.to_string()).collect();
        let pick = Rc::new(Pick { list: gtk::choice(&texts, 0), ids: options.iter().map(|(id, _)| *id).collect(), quiet: Cell::new(false) });
        pick.mark(chosen);
        // The list needs it for as long as it is there, and nobody else has to keep it.
        let all = pick.clone();
        pick.list.on("notify::selected", move |_| {
            if let Some(id) = all.ids.get(all.list.chosen()).filter(|_| !all.quiet.get()) {
                call(id);
            }
            true
        });
        pick
    }

    pub fn mark(&self, chosen: &str) {
        self.quiet.set(true);
        self.list.choose(self.ids.iter().position(|id| *id == chosen));
        self.quiet.set(false);
    }
}

/// Buttons of which one is chosen, for the games
pub struct Choices(Vec<(&'static str, Object)>);

impl Choices {
    /// The buttons go into `row` one after the other.
    pub fn new(row: &Object, options: &[(&'static str, &str)], chosen: &str, call: impl Fn(&'static str) + 'static) -> Rc<Choices> {
        let buttons = options.iter().map(|(id, text)| (*id, gtk::button(text).hexpand()));
        let choices = Rc::new(Choices(buttons.collect()));
        let call = Rc::new(call);
        for (id, button) in &choices.0 {
            let (id, call, all) = (*id, call.clone(), Rc::downgrade(&choices));
            on_click(button.clone(), move || {
                if let Some(all) = all.upgrade() {
                    all.mark(id);
                }
                call(id);
            });
            row.clone().wrap(button);
        }
        choices.mark(chosen);
        // The buttons need it for as long as they are there, and nobody else has to keep it.
        std::mem::forget(choices.clone());
        choices
    }

    pub fn mark(&self, chosen: &str) {
        for (id, button) in &self.0 {
            button.set_class("suggested-action", *id == chosen);
        }
    }
}
