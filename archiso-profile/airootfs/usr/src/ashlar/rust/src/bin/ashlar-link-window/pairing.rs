//! Adding a computer: both show the same six digits, and both users say so.

use crate::Link;
use crate::app::{button, group, line, main_button, note, text};
use crate::gtk::{self, Object, app as window};
use ashlar_native::approve::{self, Answer, Safe};
use ashlar_native::link::{self, Card, Found, PAIR_PORT};
use ashlar_native::lock::wait_text;
use std::cell::RefCell;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

enum News {
    /// Computers that wait for a new one, too
    Others(Vec<Found>),
    /// The digits of this computer and that one. The thread waits for the answer.
    Code(Card, String, mpsc::Sender<bool>),
    Done(Result<String, String>),
}

/// What the threads share. When the page goes away they end.
#[derive(Default)]
struct Shared {
    ends: AtomicBool,
    /// Only one at a time
    busy: AtomicBool,
}

fn meet(stream: &TcpStream, starts: bool, line: &gtk::Line<News>) -> Result<String, String> {
    let own = Card::own().map_err(|error| error.to_string())?;
    let agrees = |other: &Card, digits: &str| {
        let (tell, answer) = mpsc::channel();
        line.send(News::Code(other.clone(), digits.into(), tell));
        // The page drops its end when the user leaves.
        answer.recv().unwrap_or(false)
    };
    let other = link::pair(stream, &own, starts, agrees)?;
    let address = match stream.peer_addr() {
        Ok(SocketAddr::V4(address)) => Some(*address.ip()),
        _ => None,
    };
    let name = other.name.clone();
    link::add(other, address).map_err(|error| format!("It could not be saved: {error}"))?;
    Ok(name)
}

fn listen(shared: &Shared, line: &gtk::Line<News>) {
    let Ok(listener) = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PAIR_PORT)) else {
        return line.send(News::Done(Err("Another program uses the port for adding computers.".into())));
    };
    let _ = listener.set_nonblocking(true);
    while !shared.ends.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) if !shared.busy.swap(true, Ordering::SeqCst) => {
                let _ = stream.set_nonblocking(false);
                let result = meet(&stream, false, line);
                shared.busy.store(false, Ordering::SeqCst);
                line.send(News::Done(result));
            }
            _ => thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn look(shared: &Shared, line: &gtk::Line<News>) {
    while !shared.ends.load(Ordering::SeqCst) {
        let found = link::find(Duration::from_millis(1200)).unwrap_or_default();
        line.send(News::Others(found.into_iter().filter(|found| found.pairs).collect()));
        thread::sleep(Duration::from_millis(800));
    }
}

struct Page {
    list: Object,
    rows: RefCell<Vec<Object>>,
    shown: RefCell<Vec<Found>>,
    state: Object,
    /// The part with the digits
    question: Object,
    digits: Object,
    asks: Object,
    pin: Object,
    answer: RefCell<Option<mpsc::Sender<bool>>>,
}

impl Page {
    fn hear(&self, news: News, connect: &Rc<dyn Fn(Found)>) {
        match news {
            News::Others(found) if *self.shown.borrow() != found => {
                for row in self.rows.take() {
                    self.list.take_out(&row);
                }
                for other in &found {
                    let (connect, this) = (connect.clone(), other.clone());
                    let row = line(&other.name, "", &main_button("Connect", move || connect(this.clone())));
                    self.list.clone().with(&row);
                    self.rows.borrow_mut().push(row);
                }
                self.list.show(!found.is_empty());
                self.shown.replace(found);
            }
            News::Others(_) => (),
            News::Code(other, digits, answer) => {
                self.asks.set_text(&format!("Does {} show the same number?", other.name));
                self.digits.set_text(&digits);
                self.answer.replace(Some(answer));
                self.list.show(false);
                self.question.show(true);
                self.state.set_text("");
            }
            News::Done(result) => {
                self.close_question();
                self.state.set_text(&match result {
                    Ok(name) => format!("✓ {name} is added. The two can reach each other now."),
                    Err(error) => error,
                });
            }
        }
    }

    fn close_question(&self) {
        self.answer.take();
        self.pin.clear_typed();
        self.question.show(false);
        self.list.show(!self.shown.borrow().is_empty());
    }

    fn agree(self: &Rc<Self>) {
        let page = self.clone();
        let yes = move |page: &Page| {
            if let Some(answer) = page.answer.take() {
                let _ = answer.send(true);
                page.question.show(false);
                page.pin.clear_typed();
                page.state.set_text("Waiting for the other computer…");
            }
        };
        if !Safe::default().is_set() {
            return yes(&page);
        }
        let entered = format!("{}\n", self.pin.typed().trim());
        self.pin.clear_typed();
        gtk::in_background(move || approve::ask("pin-check", &entered), move |answer| match answer.as_deref().and_then(Answer::read) {
            Some(Answer::Right) => yes(&page),
            Some(Answer::Wait(time)) => page.state.set_text(&wait_text(time)),
            Some(Answer::Closed(why)) => page.state.set_text(&why),
            Some(Answer::Wrong) => page.state.set_text("That is not the PIN of this computer."),
            None => page.state.set_text("The PIN could not be checked. Try again."),
        });
    }
}

pub fn page_for(link: &Rc<Link>) -> Object {
    let has_pin = Safe::default().is_set();
    let page = Rc::new(Page {
        list: gtk::column(0).class("group"),
        rows: RefCell::default(),
        shown: RefCell::default(),
        state: text(""),
        question: gtk::column(12),
        digits: gtk::label("").class("link-digits"),
        asks: text("").class("heading"),
        pin: gtk::password_field("PIN of this computer"),
        answer: RefCell::default(),
    });
    page.list.show(false);
    page.question.show(false);
    page.pin.show(has_pin);
    let (yes, enter, no) = (page.clone(), page.clone(), page.clone());
    page.pin.on("activate", move |_| {
        enter.agree();
        true
    });
    let answers = window::wrapping_row(8)
        .wrap(&main_button("Yes, the Same", move || yes.agree()).hexpand())
        .wrap(&button("No, Stop", move || no.close_question()).hexpand());
    page.question.clone().with(&page.asks).with(&page.digits).with(&page.pin).with(&answers);

    let shared = Arc::new(Shared::default());
    // The threads tell the line, the line the page, and the page's buttons use the line again.
    let connect: Rc<RefCell<Option<Rc<dyn Fn(Found)>>>> = Rc::default();
    let (hears, tapped) = (page.clone(), connect.clone());
    let news = gtk::line(move |news| {
        if let Some(connect) = &*tapped.borrow() {
            hears.hear(news, connect);
        }
        true
    });
    let widget = crate::page(link.back(), "Add a Computer");
    let Ok(news) = news else { return widget.with(&text("This page could not be opened. Try again.")) };
    if !link::is_running() {
        return widget.with(&note("Switch on “My computers can reach this one” first, here and on the other computer."));
    }
    let (sends, together, state) = (news.clone(), shared.clone(), page.state.clone());
    connect.replace(Some(Rc::new(move |found: Found| {
        if together.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        state.set_text(&format!("Connecting with {}…", found.name));
        let (line, shared) = (sends.clone(), together.clone());
        thread::spawn(move || {
            let result = TcpStream::connect_timeout(&(found.address, PAIR_PORT).into(), Duration::from_secs(5))
                .map_err(|_| format!("{} could not be reached.", found.name))
                .and_then(|stream| meet(&stream, true, &line));
            shared.busy.store(false, Ordering::SeqCst);
            line.send(News::Done(result));
        });
    })));
    for work in [listen, look] {
        let (shared, news) = (shared.clone(), news.clone());
        thread::spawn(move || work(&shared, &news));
    }
    let waits = RefCell::new(link::Waits::new().ok());
    let leaves = page.clone();
    widget.on("unrealize", move |_| {
        shared.ends.store(true, Ordering::SeqCst);
        waits.take();
        leaves.answer.take();
        true
    });
    widget
        .with(&note("Open this page on the other computer, too. Then tap Connect on one of them."))
        .with(&group(&[]).with(&page.list))
        .with(&page.question)
        .with(&page.state)
}
