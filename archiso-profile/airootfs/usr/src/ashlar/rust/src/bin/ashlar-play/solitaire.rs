//! The window of Felt Solitaire

use crate::app::{self, Choices};
use crate::gtk::{self, Align, Object, Screen, Style};
use crate::sound::{self, Tone};
use crate::{THEME, open, save, saved};
use ashlar_native::solitaire::{Area, Card, Game, Layout, Pile, RANKS, SUITS, Table, day_number};
use ashlar_native::{clock, runtime_dir};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

const NAME: &str = "solitaire";
const ID: &str = "io.github.wilsonsamiano.FeltSolitaire";
const LOOKS: [(&str, &str); 6] =
    [THEME, ("casino", "Casino"), ("midnight", "Midnight"), ("crimson", "Crimson"), ("royal", "Royal"), ("slate", "Slate")];
/// A finger that moves less has tapped.
const TAP: f64 = 10.0;
const MOVE_MS: f64 = 170.0;
/// `ashlar-gestures` leaves one finger alone while this is there: a card carried along the bottom of the screen must not
/// change windows.
const HOLDING: &str = "ashlar-stick-game.pid";
const ESCAPE: u32 = 0xff1b;
const CONTROL: u32 = 4;

/// A card on the screen
struct Sheet {
    whole: Object,
    at: Cell<(f64, f64)>,
    /// Where it comes from, where it goes, and when it left. None while it lies still.
    way: Cell<Option<((f64, f64), (f64, f64), Option<f64>)>>,
    up: Cell<Option<bool>>,
}

struct Held {
    from: Pile,
    index: usize,
    /// The cards, and where they were
    cards: Vec<(u8, (f64, f64))>,
    moved: bool,
}

/// A card that falls off the table after a win
struct Falling {
    card: u8,
    speed: (f64, f64),
    starts: f64,
}

struct Play {
    me: Weak<Play>,
    game: RefCell<Game>,
    window: Object,
    page: Object,
    pages: Object,
    board: Object,
    menu: Object,
    room: Object,
    felt: Object,
    slots: Vec<(Pile, Object)>,
    sheets: Vec<Sheet>,
    layout: Cell<Layout>,
    held: RefCell<Option<Held>>,
    moving: Cell<bool>,
    numbers: Object,
    combo: Object,
    undo: Object,
    finish: Object,
    message: Object,
    messages: Cell<u32>,
    won: Object,
    won_text: Object,
    stats: Vec<Object>,
    sizes: Style,
}

impl Screen for Play {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

fn time(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Play {
    fn save(&self) {
        save(NAME, &self.game.borrow().saved());
    }

    fn sound(&self, tones: &'static [Tone]) {
        if self.game.borrow().sound {
            sound::play(tones);
        }
    }

    fn say(&self, text: &str) {
        self.message.set_text(text);
        self.message.set_shown(true);
        let number = self.messages.get() + 1;
        self.messages.set(number);
        self.later(2200, move |play| {
            if play.messages.get() == number {
                play.message.set_shown(false);
            }
        });
    }

    // ---- Drawing

    fn put(&self, card: u8, at: (f64, f64)) {
        let sheet = &self.sheets[usize::from(card)];
        sheet.at.set(at);
        self.felt.place(&sheet.whole, at.0, at.1, 1.0, 1.0);
    }

    fn fit(&self) {
        let (width, height) = (self.room.width(), self.room.height());
        if width == 0 || height == 0 {
            return;
        }
        let layout = Layout::new(f64::from(width), f64::from(height));
        let old = self.layout.replace(layout);
        self.let_go();
        if old.card != layout.card {
            let (wide, tall) = (layout.card.0 as i32, layout.card.1 as i32);
            let part = |percent: i32| wide * percent / 100;
            self.sizes.load(&format!(
                ".card .rank {{ font-size: {}px; }} .card .suit {{ font-size: {}px; }} .card .pip {{ font-size: {}px; }} .slot label {{ font-size: {}px; }}",
                part(31), part(27), part(56), part(45)
            ));
            for whole in self.sheets.iter().map(|sheet| &sheet.whole).chain(self.slots.iter().map(|(_, slot)| slot)) {
                whole.clone().size(wide, tall);
            }
        }
        for (pile, slot) in &self.slots {
            let area = layout.slot(*pile);
            self.felt.place(slot, area.x, area.y, 1.0, 1.0);
        }
        self.show(false);
    }

    /// Brings everything to where the game says it is.
    fn show(&self, smoothly: bool) {
        let game = self.game.borrow();
        let table = &game.table;
        let mut order: Vec<(bool, u8)> = Vec::new();
        for pile in Table::piles() {
            let cards = table.pile(pile);
            // Only the top cards of a pile can be seen, but one that is taken away shows the next.
            let hidden = if let Pile::Column(_) = pile { 0 } else { cards.len().saturating_sub(if pile == Pile::Waste { 4 } else { 2 }) };
            for (index, (card, area)) in cards.iter().zip(self.layout.get().cards(pile, cards)).enumerate() {
                let sheet = &self.sheets[usize::from(card.id)];
                if sheet.up.replace(Some(card.up)) != Some(card.up) {
                    sheet.whole.set_class("down", !card.up);
                }
                sheet.whole.set_class("hinted", false);
                let (at, to) = (sheet.at.get(), (area.x, area.y));
                let moves = smoothly && at != to;
                sheet.whole.set_shown(moves || index >= hidden);
                if moves {
                    if sheet.way.get().is_none_or(|(_, old, _)| old != to) {
                        sheet.way.set(Some((at, to, None)));
                    }
                } else {
                    sheet.way.set(None);
                    self.put(card.id, to);
                }
                order.push((moves, card.id));
            }
        }
        order.sort_by_key(|(moves, _)| *moves); // which leaves the order of the others as it is
        for (_, card) in order {
            self.felt.raise(&self.sheets[usize::from(card)].whole);
        }
        self.show_numbers(&game);
        self.undo.enable(game.can_undo());
        self.finish.show(game.can_finish());
        self.combo.show(table.combo >= 2 && !game.is_over());
        self.combo.set_text(&format!("×{} in a row", table.combo));
        for (look, _) in LOOKS {
            self.page.set_class(look, game.look == look);
        }
        drop(game);
        if smoothly {
            self.animate();
        }
    }

    fn show_numbers(&self, game: &Game) {
        let daily = if game.daily.is_some() { "Daily  ·  " } else { "" };
        self.numbers.set_text(&format!("{daily}{} points  ·  {}  ·  {} moves", game.table.score, time(game.seconds), game.table.moves));
    }

    /// Runs only while a card is on its way.
    fn animate(&self) {
        if self.moving.replace(true) {
            return;
        }
        let me = self.me.clone();
        self.felt.on_frame(move || me.upgrade().is_some_and(|play| play.move_cards()));
    }

    fn move_cards(&self) -> bool {
        let now = gtk::frame_ms();
        let mut more = false;
        for (card, sheet) in (0..).zip(&self.sheets) {
            let Some((from, to, left)) = sheet.way.get() else { continue };
            let left = left.unwrap_or(now);
            let part = ((now - left) / MOVE_MS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - part).powi(3);
            self.put(card, (from.0 + (to.0 - from.0) * eased, from.1 + (to.1 - from.1) * eased));
            sheet.way.set((part < 1.0).then_some((from, to, Some(left))));
            more |= part < 1.0;
        }
        self.moving.set(more);
        more
    }

    // ---- Playing

    /// After a move
    fn played(&self, tones: &'static [Tone]) {
        self.show(true);
        self.save();
        if self.game.borrow().is_over() {
            self.sound(sound::WIN);
            self.celebrate();
        } else {
            self.sound(tones);
        }
    }

    fn draw(&self) {
        if self.game.borrow_mut().draw() {
            self.played(sound::DRAW);
        }
    }

    fn take_back(&self) {
        if self.game.borrow_mut().undo() {
            self.played(sound::UNDO);
        }
    }

    fn hint(&self) {
        if self.game.borrow().is_over() {
            return;
        }
        let hint = self.game.borrow().hint();
        self.say(&hint.text);
        self.sound(sound::HINT);
        if let Some(card) = hint.card {
            self.sheets[usize::from(card)].whole.set_class("hinted", true);
            self.later(1600, move |play| play.sheets[usize::from(card)].whole.set_class("hinted", false));
        }
    }

    fn finish(&self, first: bool) {
        if !self.game.borrow_mut().finish_step(first) {
            return;
        }
        self.show(true);
        if self.game.borrow().is_over() {
            return self.played(sound::PLACE);
        }
        self.later(70, |play| play.finish(false));
    }

    fn deal(&self, daily: bool) {
        {
            let mut game = self.game.borrow_mut();
            if daily { game.deal_daily(clock::today()) } else { game.deal() }
        }
        self.won.show(false);
        self.pages.show_page(&self.board);
        self.played(sound::DRAW);
    }

    // ---- Fingers

    fn holding(&self, on: bool) {
        let file = runtime_dir().join(HOLDING);
        let _ = if on { std::fs::write(file, std::process::id().to_string()) } else { std::fs::remove_file(file) };
    }

    fn pressed(&self, point: (f64, f64)) {
        let game = self.game.borrow();
        if game.is_over() {
            return;
        }
        let Some((from, index)) = self.layout.get().at(&game.table, point) else { return };
        let (index, cards) = match index.and_then(|index| Some((index, game.table.held(from, index)?))) {
            Some((index, cards)) => (index, cards.iter().map(|card| (card.id, self.sheets[usize::from(card.id)].at.get())).collect()),
            None => (0, Vec::new()),
        };
        self.holding(true);
        *self.held.borrow_mut() = Some(Held { from, index, cards, moved: false });
    }

    fn dragged(&self, by: (f64, f64)) {
        let mut held = self.held.borrow_mut();
        let Some(held) = held.as_mut() else { return };
        if !held.moved {
            if by.0.hypot(by.1) < TAP {
                return;
            }
            held.moved = true;
            for (card, _) in &held.cards {
                let sheet = &self.sheets[usize::from(*card)];
                sheet.way.set(None);
                sheet.whole.set_class("held", true);
                self.felt.raise(&sheet.whole);
            }
        }
        for (card, at) in &held.cards {
            self.put(*card, (at.0 + by.0, at.1 + by.1));
        }
    }

    fn released(&self) {
        let Some(held) = self.held.take() else { return };
        // The gestures look once more when the finger is gone.
        self.later(400, |play| {
            if play.held.borrow().is_none() {
                play.holding(false);
            }
        });
        for (card, _) in &held.cards {
            self.sheets[usize::from(*card)].whole.set_class("held", false);
        }
        if !held.moved {
            return self.tapped(&held);
        }
        let Some((first, _)) = held.cards.first() else { return };
        let (layout, at) = (self.layout.get(), self.sheets[usize::from(*first)].at.get());
        let area = Area { x: at.0, y: at.1, width: layout.card.0, height: layout.card.1 };
        let to = layout.place_for(&self.game.borrow().table, held.from, held.index, area);
        if to.is_some_and(|to| self.game.borrow_mut().play(held.from, held.index, to)) {
            self.played(sound::PLACE);
        } else {
            self.show(true); // back to where they were
        }
    }

    /// One tap is enough: the card goes to the best place there is.
    fn tapped(&self, held: &Held) {
        match held.from {
            Pile::Stock => return self.draw(),
            Pile::Foundation(_) => return, // Taken back only by dragging, as it costs points
            _ if held.cards.is_empty() => return,
            _ => {}
        }
        let to = self.game.borrow().table.places_for(held.from, held.index).first().copied();
        if to.is_some_and(|to| self.game.borrow_mut().play(held.from, held.index, to)) {
            self.played(sound::PLACE);
        } else {
            self.say("This card can't go anywhere now");
            self.sound(sound::NO);
        }
    }

    /// Nothing is held anymore, whatever the finger does.
    fn let_go(&self) {
        if let Some(held) = self.held.take() {
            self.holding(false);
            for (card, _) in &held.cards {
                self.sheets[usize::from(*card)].whole.set_class("held", false);
            }
            self.show(true);
        }
    }

    // ---- Winning

    /// The cards bounce off the table one after the other.
    fn celebrate(&self) {
        let table = &self.game.borrow().table;
        let mut falling: Vec<Falling> = Vec::new();
        for rank in (0..13).rev() {
            for (suit, cards) in table.foundations.iter().enumerate() {
                let number = falling.len() as f64;
                let across = 90.0 + (number * 37.0) % 260.0;
                // To the side with more room
                let away = self.layout.get().slot(Pile::Foundation(suit)).x > f64::from(self.room.width()) / 2.0;
                let speed = (if away { -across } else { across }, -((number * 53.0) % 220.0));
                falling.push(Falling { card: cards[rank].id, speed, starts: MOVE_MS + number * 70.0 });
            }
        }
        let (me, mut began, mut last) = (self.me.clone(), None, 0.0);
        self.felt.on_frame(move || {
            let Some(play) = me.upgrade() else { return false };
            let now = gtk::frame_ms();
            let since = now - *began.get_or_insert(now);
            let seconds = ((now - last) / 1000.0).clamp(0.0, 0.05);
            last = now;
            if !play.game.borrow().is_over() || since > 60_000.0 {
                return false;
            }
            let (width, height) = (f64::from(play.room.width()), f64::from(play.room.height()));
            let card_size = play.layout.get().card;
            falling.retain_mut(|one| {
                if since < one.starts {
                    return true;
                }
                let sheet = &play.sheets[usize::from(one.card)];
                sheet.whole.set_shown(true);
                let (x, y) = sheet.at.get();
                one.speed.1 += 1500.0 * seconds;
                let (x, mut y) = (x + one.speed.0 * seconds, y + one.speed.1 * seconds);
                if y > height - card_size.1 {
                    y = height - card_size.1;
                    one.speed.1 *= -0.78;
                }
                play.put(one.card, (x, y));
                let there = x > -card_size.0 && x < width;
                sheet.whole.set_shown(there);
                there
            });
            !falling.is_empty()
        });
        self.later(1500, |play| {
            let game = play.game.borrow();
            if game.is_over() {
                let daily = match (game.daily, game.stats.daily_streak) {
                    (Some(_), days) if days > 1 => format!("\n{days} daily deals in a row"),
                    (Some(_), _) => "\nThis was the daily deal".into(),
                    _ => String::new(),
                };
                let table = &game.table;
                play.won_text.set_text(&format!("{} points in {} with {} moves{daily}", table.score, time(game.seconds), table.moves));
                play.won.show(true);
            }
        });
    }

    fn open_menu(&self) {
        self.let_go();
        let game = self.game.borrow();
        let stats = &game.stats;
        let rate = if stats.played == 0 { 0 } else { (stats.wins * 100 + stats.played / 2) / stats.played };
        let fastest = if stats.fastest == 0 { "–".into() } else { time(stats.fastest) };
        let daily = stats.daily_streak(day_number(clock::today()));
        let values = [
            stats.played.to_string(), stats.wins.to_string(), format!("{rate} %"), stats.best.to_string(), fastest,
            stats.streak.to_string(), daily.to_string(),
        ];
        for (label, value) in self.stats.iter().zip(values) {
            label.set_text(&value);
        }
        self.pages.show_page(&self.menu);
    }

    fn key(&self, key: u32) -> bool {
        let letter = char::from_u32(key).unwrap_or_default().to_ascii_lowercase();
        match letter {
            'z' if gtk::modifiers() & CONTROL != 0 => self.take_back(),
            _ if key == ESCAPE => {
                self.won.show(false);
                self.pages.show_page(&self.board);
            }
            ' ' => self.draw(),
            'h' => self.hint(),
            'a' => self.finish(true),
            'n' => self.open_menu(),
            _ => return false,
        }
        true
    }
}

fn card(id: u8) -> Object {
    let card = Card { id, up: true };
    // Without the last sign, a font may draw a colored picture instead.
    let suit = format!("{}\u{fe0e}", SUITS[card.suit()]);
    let corner = gtk::row(2).with(&gtk::label(RANKS[card.rank()]).class("rank")).with(&gtk::label(&suit).class("suit"));
    let pip = gtk::label(&suit).class("pip").vexpand().valign(Align::Center);
    gtk::column(0).class("card").with(&corner.margins(1, 6, 0)).with(&pip).clipped().pass_through()
}

fn heading(text: &str) -> Object {
    gtk::label(text).class("heading").left()
}

fn fill(window: &Object) -> Object {
    let mut game = Game::from_saved(&saved(NAME));
    let look = LOOKS.iter().map(|(id, _)| *id).find(|id| *id == game.look).unwrap_or(THEME.0);
    game.look = look.into();
    let play = Rc::new_cyclic(|me: &Weak<Play>| {
        let button = |text: &str, call: fn(&Play)| {
            let me = me.clone();
            app::button(text, move || {
                if let Some(play) = me.upgrade() {
                    call(&play);
                }
            })
        };
        let felt = gtk::fixed().pass_through();
        let slots: Vec<(Pile, Object)> = Table::piles()
            .map(|pile| {
                let text = match pile {
                    Pile::Stock => "↻".into(),
                    Pile::Foundation(suit) => format!("{}\u{fe0e}", SUITS[suit]),
                    _ => String::new(),
                };
                let slot = gtk::row(0).class("slot").with(&gtk::label(&text).hexpand());
                felt.put(&slot, 0, 0);
                (pile, slot)
            })
            .collect();
        let sheet = |id| {
            let whole = card(id);
            whole.set_class("red", Card { id, up: true }.is_red());
            felt.put(&whole, 0, 0);
            Sheet { whole, at: Cell::new((0.0, 0.0)), way: Cell::new(None), up: Cell::new(None) }
        };
        let sheets = (0..52).map(sheet).collect();

        let numbers = gtk::label("").class("numbers").left();
        let combo = gtk::label("").class("combo");
        let undo = button("Undo", Play::take_back);
        let finish = button("Finish", |play| play.finish(true)).class("suggested-action");
        let tools = gtk::app::wrapping_row(8).class("tools");
        let about = gtk::row(14).with(&numbers).with(&combo).hexpand();
        for part in [&about, &finish, &undo, &button("Hint", Play::hint), &button("Menu", Play::open_menu)] {
            let _ = tools.clone().wrap(part);
        }
        let room = gtk::app::area().hexpand().vexpand();
        let table = gtk::overlay(&room).clipped().vexpand();
        table.add_overlay(&felt);
        let message = gtk::label("").class("message").wrapped().halign(Align::Center).valign(Align::End).margins(0, 20, 26).pass_through();
        message.set_shown(false);
        table.add_overlay(&message);
        let won_text = gtk::label("").wrapped().lines_centered();
        let again = gtk::app::wrapping_row(8).class("choices");
        let again = again.wrap(&button("New game", |play| play.deal(false)).class("suggested-action")).wrap(&button("Daily deal", |play| play.deal(true)));
        let won = gtk::column(16).class("panel").centered().with(&gtk::label("You win!").class("big")).with(&won_text).with(&again);
        won.show(false);
        table.add_overlay(&won);
        let board = gtk::column(0).with(&tools).with(&table);

        let choose = |call: fn(&mut Game, &'static str)| {
            let me = me.clone();
            move |chosen| {
                if let Some(play) = me.upgrade() {
                    call(&mut play.game.borrow_mut(), chosen);
                    play.save();
                    play.show(false);
                }
            }
        };
        let row = || gtk::app::wrapping_row(8).class("choices");
        let draws = row();
        Choices::new(&draws, &[("1", "Turn over 1 card"), ("3", "Turn over 3 cards")], if game.next_draw == 3 { "3" } else { "1" }, choose(|game, chosen| {
            game.next_draw = if chosen == "3" { 3 } else { 1 };
            if !game.begun {
                game.draw = game.next_draw;
            }
        }));
        let deals = row().wrap(&button("New game", |play| play.deal(false)).class("suggested-action")).wrap(&button("Daily deal", |play| play.deal(true)));
        let looks = row();
        Choices::new(&looks, &LOOKS, look, choose(|game, chosen| game.look = chosen.into()));
        let sounds = row();
        Choices::new(&sounds, &[("on", "On"), ("off", "Off")], if game.sound { "on" } else { "off" }, choose(|game, chosen| game.sound = chosen == "on"));
        let names = ["Played", "Won", "Win rate", "Best score", "Fastest win", "Wins in a row", "Daily deals in a row"];
        let stats: Vec<Object> = names.iter().map(|_| gtk::label("0").class("number")).collect();
        let grid = row();
        for (value, name) in stats.iter().zip(names) {
            let _ = grid.clone().wrap(&gtk::column(2).class("cell").with(value).with(&gtk::label(name)).size(130, -1));
        }
        let menu = gtk::column(12)
            .with(&row().wrap(&button("Back to the game", |play| play.pages.show_page(&play.board)).class("suggested-action")))
            .with(&heading("New game"))
            .with(&deals)
            .with(&gtk::label("The daily deal has the same cards for everybody today.").wrapped().left())
            .with(&draws)
            .with(&gtk::label("The number of cards is for the next game, unless this one has not begun.").wrapped().left())
            .with(&heading("Table"))
            .with(&looks)
            .with(&heading("Sounds"))
            .with(&sounds)
            .with(&heading("Your games"))
            .with(&grid);
        let menu = gtk::column_scroller(&menu.margins(18, 22, 22));
        let pages = gtk::stack(150);
        gtk::app::fade(&pages);
        pages.add_page(&board);
        pages.add_page(&menu);
        Play {
            me: me.clone(),
            game: RefCell::new(game),
            window: window.clone(),
            page: gtk::column(0).class("play").with(&pages.clone().vexpand()),
            pages,
            board,
            menu,
            room,
            felt,
            slots,
            sheets,
            layout: Cell::new(Layout::new(1.0, 1.0)),
            held: RefCell::new(None),
            moving: Cell::new(false),
            numbers,
            combo,
            undo,
            finish,
            message,
            messages: Cell::new(0),
            won,
            won_text,
            stats,
            sizes: Style::new(811),
        }
    });

    let fit = play.clone(); // which keeps it for as long as the window is there
    play.room.on("resize", move |_| {
        // Sizes cannot change while GTK is giving them out.
        fit.later(0, Play::fit);
        true
    });
    let finger = gtk::drag_gesture();
    let point = |values: &[gtk::Value]| (values[1].double(), values[2].double());
    finger.on("drag-begin", play.handler(move |play, values| play.pressed(point(values))));
    finger.on("drag-update", play.handler(move |play, values| play.dragged(point(values))));
    finger.on("drag-end", play.handler(|play, _| play.released()));
    finger.on("cancel", play.handler(|play, _| play.let_go()));
    play.room.add_controller(finger);
    let (keys, me) = (gtk::key_controller(), Rc::downgrade(&play));
    keys.on("key-pressed", move |values| me.upgrade().is_some_and(|play| play.key(values[1].uint())));
    window.add_controller(keys);
    // The clock stands still while the game is not in front.
    play.every(1000, |play| {
        let mut game = play.game.borrow_mut();
        if game.begun && !game.is_over() && play.window.is_active() {
            game.seconds += 1;
            play.show_numbers(&game);
        }
    });
    let me = Rc::downgrade(&play);
    window.on("close-request", move |_| {
        if let Some(play) = me.upgrade() {
            play.holding(false);
            play.save();
        }
        false // so that the window closes
    });
    play.page.clone()
}

pub fn run() -> Result<(), String> {
    open(ID, "Felt Solitaire", (1100, 760), fill)
}
