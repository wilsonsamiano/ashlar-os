//! The rules of Felt Solitaire (Klondike), its layout, and what is kept of it. The window is in
//! bin/ashlar-play/solitaire.rs.
//!
//! Points and the daily deal are the same as in github.com/wilsonsamiano/felt-solitaire.

use crate::json::{Json, object};

pub const SUITS: [&str; 4] = ["♠", "♥", "♦", "♣"];
pub const RANKS: [&str; 13] = ["A", "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K"];
const MOST_UNDO: usize = 300;
/// So many of them are saved, as the file is written after every move.
const SAVED_UNDO: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Card {
    /// 0 to 51: 13 of each suit
    pub id: u8,
    pub up: bool,
}

impl Card {
    pub fn suit(self) -> usize {
        usize::from(self.id / 13)
    }
    /// 0 is the ace, 12 the king.
    pub fn rank(self) -> usize {
        usize::from(self.id % 13)
    }
    pub fn is_red(self) -> bool {
        matches!(self.suit(), 1 | 2)
    }
    pub fn name(self) -> String {
        format!("{}{}", RANKS[self.rank()], SUITS[self.suit()])
    }
}

/// Numbers that look random, always the same ones for the same start (mulberry32, as in the web version)
pub struct Random(pub u32);

impl Random {
    pub fn new() -> Random {
        use std::io::Read;
        let mut bytes = [0; 4];
        let read = std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes));
        Random(if read.is_ok() { u32::from_ne_bytes(bytes) } else { crate::now_s() as u32 })
    }

    /// From 0 up to 1
    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let a = self.0;
        let mut t = (a ^ a >> 15).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ t >> 7).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ t >> 14) / 4_294_967_296.0
    }
}

impl Default for Random {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pile {
    Stock,
    Waste,
    Foundation(usize),
    Column(usize),
}

/// The cards on the table, the last one of a pile on top
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Table {
    pub stock: Vec<Card>,
    pub waste: Vec<Card>,
    pub foundations: [Vec<Card>; 4],
    pub columns: [Vec<Card>; 7],
    pub score: i32,
    pub moves: u32,
    /// Cards put on the foundations one after the other
    pub combo: i32,
}

impl Table {
    fn deal(mut random: Random) -> Table {
        let mut deck: Vec<Card> = (0..52).map(|id| Card { id, up: false }).collect();
        for i in (1..52).rev() {
            deck.swap(i, (random.next() * (i + 1) as f64) as usize);
        }
        let mut table = Table::default();
        for (size, column) in table.columns.iter_mut().enumerate() {
            column.extend((0..=size).filter_map(|_| deck.pop()));
            if let Some(card) = column.last_mut() {
                card.up = true;
            }
        }
        table.stock = deck;
        table
    }

    pub fn pile(&self, pile: Pile) -> &Vec<Card> {
        match pile {
            Pile::Stock => &self.stock,
            Pile::Waste => &self.waste,
            Pile::Foundation(suit) => &self.foundations[suit],
            Pile::Column(column) => &self.columns[column],
        }
    }

    fn pile_mut(&mut self, pile: Pile) -> &mut Vec<Card> {
        match pile {
            Pile::Stock => &mut self.stock,
            Pile::Waste => &mut self.waste,
            Pile::Foundation(suit) => &mut self.foundations[suit],
            Pile::Column(column) => &mut self.columns[column],
        }
    }

    pub fn piles() -> impl Iterator<Item = Pile> {
        let foundations = (0..4).map(Pile::Foundation);
        [Pile::Stock, Pile::Waste].into_iter().chain(foundations).chain((0..7).map(Pile::Column))
    }

    /// The cards that move when this one does. None if it has to stay.
    pub fn held(&self, from: Pile, index: usize) -> Option<&[Card]> {
        let cards = self.pile(from).get(index..).filter(|cards| cards.first().is_some_and(|card| card.up))?;
        match from {
            Pile::Stock => None,
            Pile::Column(_) => Some(cards),
            _ => (cards.len() == 1).then_some(cards),
        }
    }

    fn fits(&self, card: Card, alone: bool, to: Pile) -> bool {
        match to {
            Pile::Foundation(suit) => alone && card.suit() == suit && card.rank() == self.foundations[suit].len(),
            Pile::Column(column) => match self.columns[column].last() {
                Some(top) => top.up && top.is_red() != card.is_red() && top.rank() == card.rank() + 1,
                None => card.rank() == 12,
            },
            _ => false,
        }
    }

    pub fn can_move(&self, from: Pile, index: usize, to: Pile) -> bool {
        let to_other = from != to && !matches!((from, to), (Pile::Foundation(_), Pile::Foundation(_)));
        to_other && self.held(from, index).is_some_and(|cards| self.fits(cards[0], cards.len() == 1, to))
    }

    /// All places the card can go to, the best one first
    pub fn places_for(&self, from: Pile, index: usize) -> Vec<Pile> {
        let mut places: Vec<Pile> = Self::piles().filter(|&to| self.can_move(from, index, to)).collect();
        // A free column is worth keeping, and a king that lies on nothing gains nothing by moving.
        let empty = |pile: &Pile| self.pile(*pile).is_empty() && matches!(pile, Pile::Column(_));
        places.sort_by_key(empty);
        if index == 0 && matches!(from, Pile::Column(_)) {
            places.retain(|pile| !empty(pile));
        }
        places
    }

    fn shift(&mut self, from: Pile, index: usize, to: Pile) {
        let cards = self.pile_mut(from).split_off(index);
        self.pile_mut(to).extend(cards);
        let mut points = 0;
        if let Pile::Foundation(_) = to {
            self.combo += 1;
            points = 10 + if self.combo >= 2 { self.combo * 2 } else { 0 };
        } else {
            self.combo = 0;
            points += match from {
                Pile::Waste => 5,
                Pile::Foundation(_) => -15,
                _ => 0,
            };
        }
        if let Pile::Column(column) = from
            && let Some(card) = self.columns[column].last_mut()
            && !card.up
        {
            card.up = true;
            points += 5;
        }
        self.score = (self.score + points).max(0);
        self.moves += 1;
    }

    fn draw(&mut self, count: usize) {
        if self.stock.is_empty() {
            self.stock.extend(self.waste.drain(..).rev().map(|card| Card { up: false, ..card }));
        } else {
            let left = self.stock.len().saturating_sub(count);
            self.waste.extend(self.stock.drain(left..).rev().map(|card| Card { up: true, ..card }));
        }
        self.combo = 0;
        self.moves += 1;
    }

    pub fn is_won(&self) -> bool {
        self.foundations.iter().all(|cards| cards.len() == 13)
    }

    /// Letters for the cards, "-" in front of one that lies face down
    fn text(&self) -> String {
        let mut text = String::new();
        for pile in Self::piles() {
            for card in self.pile(pile) {
                if !card.up {
                    text.push('-');
                }
                text.push(char::from(if card.id < 26 { b'A' + card.id } else { b'a' + card.id - 26 }));
            }
            text.push(',');
        }
        text + &format!("{},{},{}", self.score, self.moves, self.combo)
    }

    /// None if it is not a whole deck in piles that can be.
    fn from_text(text: &str) -> Option<Table> {
        let mut parts = text.split(',');
        let mut table = Table::default();
        let mut seen = [false; 52];
        for pile in Self::piles() {
            let mut up = true;
            for letter in parts.next()?.bytes() {
                let id = match letter {
                    b'-' => {
                        up = false;
                        continue;
                    }
                    b'A'..=b'Z' => letter - b'A',
                    b'a'..=b'z' => letter - b'a' + 26,
                    _ => return None,
                };
                if std::mem::replace(&mut seen[usize::from(id)], true) {
                    return None;
                }
                table.pile_mut(pile).push(Card { id, up: std::mem::replace(&mut up, true) });
            }
        }
        let in_order = |(suit, cards): (usize, &Vec<Card>)| {
            cards.iter().enumerate().all(|(rank, card)| card.suit() == suit && card.rank() == rank)
        };
        if seen.contains(&false) || !table.foundations.iter().enumerate().all(in_order) {
            return None;
        }
        table.score = parts.next()?.parse().ok()?;
        table.moves = parts.next()?.parse().ok()?;
        table.combo = parts.next()?.parse().ok()?;
        Some(table)
    }
}

/// What to do next: the card to show, if it is one, and the words
#[derive(PartialEq, Debug)]
pub struct Hint {
    pub card: Option<u8>,
    pub text: String,
}

/// Days since 1970, to tell yesterday from today
pub fn day_number((year, month, day): (i32, i32, i32)) -> i32 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Stats {
    pub played: u32,
    pub wins: u32,
    pub best: i32,
    /// In seconds, 0 before the first win
    pub fastest: u32,
    pub streak: u32,
    pub daily_streak: u32,
    /// The day of the last daily deal that was won
    daily_won: i32,
}

impl Stats {
    /// Days in a row, which end when one is missed
    pub fn daily_streak(&self, today: i32) -> u32 {
        if today - self.daily_won <= 1 { self.daily_streak } else { 0 }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Game {
    pub table: Table,
    undo: Vec<Table>,
    pub seconds: u32,
    /// The day of a daily deal
    pub daily: Option<i32>,
    /// It counts, and the clock runs, from the first move.
    pub begun: bool,
    /// Cards turned over at once: 1 or 3
    pub draw: usize,
    /// For the next game, as changing it in the middle of one would be cheating
    pub next_draw: usize,
    pub stats: Stats,
    pub look: String,
    pub sound: bool,
}

impl Game {
    pub fn new(random: Random) -> Game {
        Game {
            table: Table::deal(random),
            undo: Vec::new(),
            seconds: 0,
            daily: None,
            begun: false,
            draw: 1,
            next_draw: 1,
            stats: Stats::default(),
            look: "theme".into(),
            sound: true,
        }
    }

    fn start(&mut self, random: Random, daily: Option<i32>) {
        if self.begun && !self.is_over() {
            self.stats.streak = 0;
        }
        self.table = Table::deal(random);
        self.undo.clear();
        (self.seconds, self.daily, self.begun, self.draw) = (0, daily, false, self.next_draw);
    }

    pub fn deal(&mut self) {
        self.start(Random::new(), None);
    }

    /// The same cards for everybody on this day
    pub fn deal_daily(&mut self, today: (i32, i32, i32)) {
        let seed = today.0 * 10_000 + today.1 * 100 + today.2;
        self.start(Random(seed as u32), Some(day_number(today)));
    }

    pub fn is_over(&self) -> bool {
        self.table.is_won()
    }

    fn begin_move(&mut self) {
        if !std::mem::replace(&mut self.begun, true) {
            self.stats.played += 1;
        }
        if self.undo.len() == MOST_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(self.table.clone());
    }

    /// False if the rules do not allow it.
    pub fn play(&mut self, from: Pile, index: usize, to: Pile) -> bool {
        if !self.table.can_move(from, index, to) {
            return false;
        }
        self.begin_move();
        self.table.shift(from, index, to);
        self.note_win();
        true
    }

    /// Turns over the next cards, or the whole stock again when it is used up.
    pub fn draw(&mut self) -> bool {
        if self.table.stock.is_empty() && self.table.waste.is_empty() {
            return false;
        }
        self.begin_move();
        self.table.draw(self.draw);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() && !self.is_over()
    }

    pub fn undo(&mut self) -> bool {
        if !self.can_undo() {
            return false;
        }
        self.table = self.undo.pop().unwrap_or_default();
        true
    }

    fn note_win(&mut self) {
        if !self.is_over() {
            return;
        }
        let stats = &mut self.stats;
        stats.wins += 1;
        stats.streak += 1;
        stats.best = stats.best.max(self.table.score);
        stats.fastest = if stats.fastest == 0 { self.seconds.max(1) } else { stats.fastest.min(self.seconds.max(1)) };
        if let Some(day) = self.daily
            && day > stats.daily_won
        {
            stats.daily_streak = if day - stats.daily_won == 1 { stats.daily_streak + 1 } else { 1 };
            stats.daily_won = day;
        }
    }

    /// With every card face up the rest is no longer a question. With three cards at once it still can be, unless the
    /// stock is used up.
    pub fn can_finish(&self) -> bool {
        let table = &self.table;
        let all_up = table.columns.iter().flatten().all(|card| card.up);
        !self.is_over() && all_up && (self.draw == 1 || table.stock.is_empty() && table.waste.is_empty())
    }

    /// Plays one more card of a game that `can_finish`. One undo takes all of them back: only the `first` is noted.
    pub fn finish_step(&mut self, first: bool) -> bool {
        if !self.can_finish() {
            return false;
        }
        if first {
            self.begin_move();
        }
        let table = &mut self.table;
        let tops = std::iter::once(Pile::Waste).chain((0..7).map(Pile::Column));
        let next = tops.filter_map(|from| {
            let card = *table.pile(from).last()?;
            table.fits(card, true, Pile::Foundation(card.suit())).then_some((card.rank(), from, card.suit()))
        });
        match next.min_by_key(|(rank, ..)| *rank) {
            Some((_, from, suit)) => {
                let index = table.pile(from).len() - 1;
                table.shift(from, index, Pile::Foundation(suit));
            }
            None => table.draw(1),
        }
        self.note_win();
        true
    }

    pub fn hint(&self) -> Hint {
        let table = &self.table;
        let show = |card: Card, text: String| Hint { card: Some(card.id), text };
        let tops = std::iter::once(Pile::Waste).chain((0..7).map(Pile::Column));
        for from in tops {
            if let Some(&card) = table.pile(from).last()
                && table.can_move(from, table.pile(from).len() - 1, Pile::Foundation(card.suit()))
            {
                return show(card, format!("Move {} to its foundation", card.name()));
            }
        }
        // Whole runs that uncover a card or free a column
        for column in 0..7 {
            let Some(index) = table.columns[column].iter().position(|card| card.up) else { continue };
            let from = Pile::Column(column);
            if let Some(Pile::Column(to)) = table.places_for(from, index).first() {
                let card = table.columns[column][index];
                return show(card, format!("Move {} to column {}", card.name(), to + 1));
            }
        }
        if let Some(&card) = table.waste.last()
            && let Some(Pile::Column(to)) = table.places_for(Pile::Waste, table.waste.len() - 1).first()
        {
            return show(card, format!("Move {} to column {}", card.name(), to + 1));
        }
        // Part of a run, when that frees a card for its foundation
        for column in 0..7 {
            let cards = &table.columns[column];
            for index in 1..cards.len() {
                let below = cards[index - 1];
                let frees = below.up && table.fits(below, true, Pile::Foundation(below.suit()));
                if frees && let Some(Pile::Column(to)) = table.places_for(Pile::Column(column), index).first() {
                    return show(cards[index], format!("Move {} to column {}", cards[index].name(), to + 1));
                }
            }
        }
        let useful = |card: &Card| Table::piles().any(|to| table.fits(*card, true, to));
        let words = if table.stock.iter().chain(&table.waste).any(useful) {
            if table.stock.is_empty() { "Turn the stock over again" } else { "Draw from the stock" }
        } else {
            "No useful move left. Undo, or start a new game."
        };
        Hint { card: None, text: words.into() }
    }

    pub fn saved(&self) -> Json {
        let undo = &self.undo[self.undo.len().saturating_sub(SAVED_UNDO)..];
        let number = |number: u32| Json::Number(f64::from(number));
        let stats = &self.stats;
        object([
            ("table", self.table.text().as_str().into()),
            ("undo", Json::List(undo.iter().map(|table| table.text().as_str().into()).collect())),
            ("seconds", number(self.seconds)),
            ("daily", self.daily.map_or(Json::Null, |day| f64::from(day).into())),
            ("begun", self.begun.into()),
            ("draw", number(self.draw as u32)),
            ("next_draw", number(self.next_draw as u32)),
            ("look", self.look.as_str().into()),
            ("sound", self.sound.into()),
            ("played", number(stats.played)),
            ("wins", number(stats.wins)),
            ("best", f64::from(stats.best).into()),
            ("fastest", number(stats.fastest)),
            ("streak", number(stats.streak)),
            ("daily_streak", number(stats.daily_streak)),
            ("daily_won", f64::from(stats.daily_won).into()),
        ])
    }

    /// A game that cannot be read is dealt anew. The numbers and choices stay.
    pub fn from_saved(saved: &Json) -> Game {
        let mut game = Game::new(Random::new());
        let number = |key| saved.number(key).unwrap_or(0.0);
        let draw = |key| if number(key) == 3.0 { 3 } else { 1 };
        game.stats = Stats {
            played: number("played") as u32,
            wins: number("wins") as u32,
            best: number("best") as i32,
            fastest: number("fastest") as u32,
            streak: number("streak") as u32,
            daily_streak: number("daily_streak") as u32,
            daily_won: number("daily_won") as i32,
        };
        (game.draw, game.next_draw) = (draw("next_draw"), draw("next_draw"));
        game.sound = saved.flag("sound", true);
        if !saved.text("look").is_empty() {
            game.look = saved.text("look").into();
        }
        if let Some(table) = Table::from_text(saved.text("table")).filter(|table| !table.is_won()) {
            game.table = table;
            let undo = saved.get("undo").map(Json::list).unwrap_or_default();
            game.undo = undo.iter().filter_map(|item| match item {
                Json::Text(text) => Table::from_text(text),
                _ => None,
            }).collect();
            game.seconds = number("seconds") as u32;
            game.daily = saved.number("daily").map(|day| day as i32);
            game.begun = saved.flag("begun", false);
            game.draw = draw("draw");
        }
        game
    }
}

// ---- Where everything is

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    pub fn has(&self, (x, y): (f64, f64)) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }

    /// How much of the two is on top of each other
    fn shared(&self, other: &Area) -> f64 {
        let across = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let along = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        across.max(0.0) * along.max(0.0)
    }
}

const TALL: f64 = 1.4;
const GAP: f64 = 0.12;
const EDGE: f64 = 10.0;

/// The room for the cards. On a wide screen the stock is at the left edge and the foundations are at the right one, under
/// the thumbs that hold the tablet, and the columns get the whole height. On an upright one they are above the columns.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Layout {
    pub card: (f64, f64),
    height: f64,
    left: f64,
    wide: bool,
}

impl Layout {
    pub fn new(width: f64, height: f64) -> Layout {
        let (across, along) = ((width - 2.0 * EDGE).max(1.0), (height - 2.0 * EDGE).max(1.0));
        let wide = width > height * 1.05;
        // How many cards fit side by side and on top of each other
        let (columns, rows) = if wide { (9.0 + 8.0 * GAP + 0.5, 4.0 * TALL + 3.0 * GAP) } else { (7.0 + 6.0 * GAP, 3.3 * TALL) };
        let card = (across / columns).min(along / rows).clamp(30.0, 170.0).floor();
        Layout { card: (card, (card * TALL).floor()), height, left: ((width - card * columns) / 2.0).max(0.0).floor(), wide }
    }

    pub fn slot(&self, pile: Pile) -> Area {
        let step = self.card.0 * (1.0 + GAP);
        let row = self.card.1 + self.card.0 * GAP;
        let (column, line) = match (pile, self.wide) {
            (Pile::Stock, _) => (0.0, 0.0),
            (Pile::Waste, true) => (0.0, 1.0),
            (Pile::Waste, false) => (1.0, 0.0),
            (Pile::Foundation(suit), true) => (8.0 + 0.5 / (1.0 + GAP), suit as f64),
            (Pile::Foundation(suit), false) => (3.0 + suit as f64, 0.0),
            (Pile::Column(column), true) => (1.0 + 0.25 / (1.0 + GAP) + column as f64, 0.0),
            (Pile::Column(column), false) => (column as f64, 1.0),
        };
        let below = if line > 0.0 && !self.wide { self.card.0 * 0.1 } else { 0.0 };
        Area { x: self.left + column * step, y: EDGE + line * row + below, width: self.card.0, height: self.card.1 }
    }

    /// Where the cards of a pile are, the first one first
    pub fn cards(&self, pile: Pile, cards: &[Card]) -> Vec<Area> {
        let slot = self.slot(pile);
        let mut steps = vec![(0.0, 0.0); cards.len()];
        match pile {
            Pile::Column(_) => {
                // Closer together when the column would not fit
                let parts: Vec<f64> = cards.iter().map(|card| if card.up { 1.0 } else { 0.42 }).collect();
                let whole: f64 = parts.iter().take(cards.len().saturating_sub(1)).sum();
                let room = (self.height - EDGE - slot.y - self.card.1) / whole.max(1.0);
                // An upright screen has room to spare below, and more of a card is easier to touch.
                let step = room.min(self.card.0 * if self.wide { 0.46 } else { 0.6 }).max(6.0);
                let mut down = 0.0;
                for (at, part) in steps.iter_mut().zip(parts) {
                    at.1 = down;
                    down += part * step;
                }
            }
            Pile::Waste => {
                // The last three, fanned out
                let first = cards.len().saturating_sub(3);
                for (at, index) in steps.iter_mut().skip(first).zip(0..) {
                    let far = f64::from(index) * self.card.0 * if self.wide { 0.46 } else { 0.56 };
                    *at = if self.wide { (0.0, far) } else { (far, 0.0) };
                }
            }
            _ => {}
        }
        steps.into_iter().map(|(x, y)| Area { x: (slot.x + x).round(), y: (slot.y + y).round(), ..slot }).collect()
    }

    /// The card at this place, or the empty pile there
    pub fn at(&self, table: &Table, point: (f64, f64)) -> Option<(Pile, Option<usize>)> {
        Table::piles().find_map(|pile| {
            let cards = self.cards(pile, table.pile(pile));
            let index = cards.iter().rposition(|area| area.has(point));
            (index.is_some() || self.slot(pile).has(point)).then_some((pile, index))
        })
    }

    /// Where a card goes that is let go here: of all places it can go to, the one it covers the most of. A finger
    /// need not be exact.
    pub fn place_for(&self, table: &Table, from: Pile, index: usize, held: Area) -> Option<Pile> {
        let covered = |to: Pile| {
            let mut area = self.cards(to, table.pile(to)).last().copied().unwrap_or(self.slot(to));
            if let Pile::Column(_) = to {
                (area.y, area.height) = (area.y - self.card.1 * 0.5, self.height); // anywhere below, too
            }
            area.shared(&held)
        };
        let places = Table::piles().filter(|&to| table.can_move(from, index, to)).map(|to| (covered(to), to));
        places.filter(|(shared, _)| *shared > 0.0).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, to)| to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cards(names: &str) -> Vec<Card> {
        let one = |name: &str| {
            let (up, name) = name.strip_prefix('-').map_or((true, name), |name| (false, name));
            let suit = "SHDC".find(&name[..1]).unwrap();
            let rank = RANKS.iter().position(|rank| *rank == &name[1..]).unwrap();
            Card { id: (suit * 13 + rank) as u8, up }
        };
        names.split_whitespace().map(one).collect()
    }

    fn table(stock: &str, waste: &str, columns: &[&str]) -> Table {
        let mut table = Table { stock: cards(stock), waste: cards(waste), ..Table::default() };
        for (column, names) in table.columns.iter_mut().zip(columns) {
            *column = cards(names);
        }
        table
    }

    fn game(table: Table) -> Game {
        Game { table, ..Game::new(Random(1)) }
    }

    #[test]
    fn the_daily_deal_is_the_one_of_the_web_version() {
        let mut game = game(Table::default());
        game.deal_daily((2026, 12, 28));
        // Printed by the web version's own code for this day
        assert_eq!(game.table.columns[6], cards("-H10 -D11 -S4 -H6 -S6 -D9 D6".replace("11", "J").as_str()));
        assert_eq!(game.table.columns[1], cards("-H8 S8"));
        assert_eq!(game.table.stock[..4], cards("-CA -C8 -C9 -S3")[..]);
        assert_eq!(game.table.stock.last(), cards("-D8").last());
    }

    #[test]
    fn cards_go_only_where_the_rules_allow() {
        let table = table("", "H6", &["S7", "D7", "-C2 HQ SJ", "", "DK", "SA", "D5 S4"]);
        assert_eq!(table.places_for(Pile::Waste, 0), [Pile::Column(0)]);
        assert_eq!(table.places_for(Pile::Column(5), 0), [Pile::Foundation(0)]);
        assert_eq!(table.held(Pile::Column(2), 1).unwrap().len(), 2);
        assert!(table.held(Pile::Column(2), 0).is_none() && table.held(Pile::Column(3), 0).is_none());
        // A king that lies on nothing stays, but may be put into another free column by hand.
        assert!(table.places_for(Pile::Column(4), 0).is_empty() && table.can_move(Pile::Column(4), 0, Pile::Column(3)));
        assert!(!table.can_move(Pile::Column(0), 0, Pile::Column(0)));
    }

    #[test]
    fn points_undo_and_the_stock() {
        let mut game = game(table("-C5 -C4 -C3", "", &["-H9 SA", "S2", "HA"]));
        assert!(game.play(Pile::Column(0), 1, Pile::Foundation(0)));
        assert_eq!((game.table.score, game.table.columns[0][0].up), (15, true));
        assert!(game.play(Pile::Column(1), 0, Pile::Foundation(0)));
        assert_eq!(game.table.score, 15 + 14);
        assert!(game.undo() && game.undo() && !game.undo());
        assert_eq!((game.table.score, game.table.columns[0][0].up, game.stats.played), (0, false, 1));
        game.draw = 3;
        assert!(game.draw());
        assert_eq!(game.table.waste, cards("C3 C4 C5"));
        assert!(game.draw());
        assert_eq!(game.table.stock, cards("-C5 -C4 -C3"));
    }

    #[test]
    fn a_game_with_all_cards_up_finishes_itself() {
        let run = |suits: [&str; 2]| {
            (0..13).rev().map(|rank| format!("{}{}", suits[rank % 2], RANKS[rank])).collect::<Vec<_>>().join(" ")
        };
        let (a, b, c, d) = (run(["S", "H"]), run(["H", "S"]), run(["D", "C"]), run(["C", "D"]));
        // The last run is in the stock, in the worst order.
        let down: Vec<String> = d.split(' ').map(|name| format!("-{name}")).collect();
        let mut game = game(table(&down.join(" "), "", &[&a, &b, &c]));
        assert!(game.can_finish());
        let mut steps = 0;
        while game.finish_step(steps == 0) {
            steps += 1;
            assert!(steps < 500);
        }
        assert!(game.is_over() && game.undo.len() == 1);
        assert_eq!((game.stats.wins, game.stats.streak, game.stats.fastest), (1, 1, 1));
        game.draw = 3;
        assert!(!game.can_finish() && !game.can_undo());
    }

    #[test]
    fn hints_are_useful() {
        let hint = |table| game(table).hint();
        assert_eq!(hint(table("", "", &["-C2 SA"])).text, "Move A♠ to its foundation");
        assert_eq!(hint(table("", "", &["-C2 H6", "S7"])), Hint { card: Some(18), text: "Move 6♥ to column 2".into() });
        assert_eq!(hint(table("-D9", "", &["SK", "S10"])).text, "Draw from the stock");
        // Moving a king from one free column to another is no hint.
        assert!(hint(table("-D4", "", &["SK"])).text.starts_with("No useful move"));
        assert_eq!(hint(table("", "", &["-C9 HA S7", "D8"])).text, "Move 7♠ to column 2");
    }

    #[test]
    fn it_goes_on_where_it_was() {
        let mut game = Game::new(Random(7));
        game.next_draw = 3;
        game.deal_daily((2026, 12, 28));
        for _ in 0..70 {
            game.draw();
        }
        (game.seconds, game.sound, game.look) = (90, false, "royal".into());
        let mut again = Game::from_saved(&Json::parse(&game.saved().to_string()).unwrap());
        assert_eq!(again.undo.len(), SAVED_UNDO);
        again.undo = game.undo.clone();
        assert_eq!(again, game);
        // A file that was damaged gives a new game, and keeps the numbers.
        let mut saved = game.saved();
        saved.set("table", "A,B".into());
        let again = Game::from_saved(&saved);
        assert_eq!((again.table.moves, again.stats.played, again.draw), (0, 1, 3));
        assert_eq!(again.table.columns.iter().map(Vec::len).sum::<usize>() + again.table.stock.len(), 52);
    }

    #[test]
    fn days_in_a_row() {
        assert_eq!(day_number((1970, 1, 1)), 0);
        assert_eq!(day_number((2024, 3, 1)) - day_number((2024, 2, 28)), 2);
        assert_eq!(day_number((2027, 1, 1)) - day_number((2026, 12, 31)), 1);
        let mut game = game(Table::default());
        for (day, streak) in [(10, 1), (11, 2), (11, 2), (13, 1)] {
            game.daily = Some(day);
            for (suit, cards) in game.table.foundations.iter_mut().enumerate() {
                *cards = (0..13).map(|rank| Card { id: (suit * 13 + rank) as u8, up: true }).collect();
            }
            game.note_win();
            assert_eq!(game.stats.daily_streak(day), streak);
        }
        assert_eq!((game.stats.daily_streak(14), game.stats.daily_streak(15)), (1, 0));
    }

    #[test]
    fn everything_fits_on_every_screen() {
        let mut deal = Table::deal(Random(3));
        // The longest column there can be
        deal.columns[6] = cards("-S2 -S3 -S4 -S5 -S6 -S7 HK SQ HJ S10 H9 S8 H7 C6 H5 C4 H3 C2 HA");
        for (width, height) in [(1280.0, 700.0), (853.0, 1130.0), (640.0, 700.0), (426.0, 1130.0), (560.0, 700.0), (360.0, 300.0)] {
            let layout = Layout::new(width, height);
            for pile in Table::piles() {
                for area in layout.cards(pile, deal.pile(pile)).iter().chain([&layout.slot(pile)]) {
                    assert!(area.x >= 0.0 && area.x + area.width <= width, "{width}x{height} {pile:?} {area:?}");
                    assert!(area.y + area.height <= height.max(400.0), "{width}x{height} {pile:?} {area:?}");
                }
            }
            // No pile lies on another.
            let slots: Vec<Area> = Table::piles().map(|pile| layout.slot(pile)).collect();
            assert!(slots.iter().enumerate().all(|(i, a)| slots[..i].iter().all(|b| a.shared(b) == 0.0)));
        }
        // Large enough for a finger, on the whole screen either way round
        assert!(Layout::new(1280.0, 700.0).card.0 >= 110.0 && Layout::new(853.0, 1130.0).card.0 >= 105.0);
    }

    #[test]
    fn a_finger_need_not_be_exact() {
        let table = table("", "H6", &["S7", "C7", "D7"]);
        let layout = Layout::new(1280.0, 700.0);
        let near = |pile, x: f64, y: f64| {
            let slot = layout.slot(pile);
            layout.place_for(&table, Pile::Waste, 0, Area { x: slot.x + x, y: slot.y + y, ..slot })
        };
        assert_eq!(near(Pile::Column(0), 50.0, 60.0), Some(Pile::Column(0)));
        assert_eq!(near(Pile::Column(1), -50.0, 200.0), Some(Pile::Column(1)));
        assert_eq!(near(Pile::Foundation(0), 0.0, 0.0), None);
        let first = layout.slot(Pile::Column(0));
        assert_eq!(layout.at(&table, (first.x + 5.0, first.y + 5.0)), Some((Pile::Column(0), Some(0))));
        assert_eq!(layout.at(&table, (first.x - 5.0, first.y + 5.0)), None);
    }
}
