//! The window of Tic-Tac-Toe

use crate::app::{self, Choices};
use crate::gtk::{self, Object, Screen, Style};
use crate::{THEME, open, save, saved, sound};
use ashlar_native::solitaire::Random;
use ashlar_native::spawn;
use ashlar_native::tictactoe::{End, Game, Level, Mark, choose, end};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

const NAME: &str = "tic-tac-toe";
const ID: &str = "io.github.wilsonsamiano.TicTacToe";
const LOOKS: [(&str, &str); 6] =
    [THEME, ("midnight", "Midnight"), ("light", "Light"), ("neon", "Neon"), ("sunset", "Sunset"), ("camo", "Camo")];
const SPACE: i32 = 10;

struct Play {
    me: Weak<Play>,
    game: RefCell<Game>,
    random: RefCell<Random>,
    /// Counts the games, so that a move the tablet was still thinking about is not made in the next one
    round: Cell<u32>,
    page: Object,
    both: Object,
    room: Object,
    squares: Vec<Object>,
    status: Object,
    numbers: [Object; 3],
    names: [Object; 3],
    levels: Object,
    /// For the size of the marks
    sizes: Style,
    size: Cell<i32>,
}

impl Screen for Play {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

impl Play {
    fn change(&self, change: impl FnOnce(&mut Game)) {
        change(&mut self.game.borrow_mut());
        save(NAME, &self.game.borrow().saved());
    }

    fn restart(&self) {
        self.change(Game::restart);
        self.round.set(self.round.get() + 1);
        self.show();
        self.let_tablet_play();
    }

    fn tapped(&self, square: usize) {
        if self.game.borrow().tablets_turn() {
            return;
        }
        if end(&self.game.borrow().board).is_some() {
            return self.restart(); // The board is the largest button there is.
        }
        self.put(square);
        self.let_tablet_play();
    }

    fn put(&self, square: usize) {
        let mut done = false;
        self.change(|game| done = game.play(square));
        if done {
            self.show();
            let won = matches!(end(&self.game.borrow().board), Some(End::Won(..)));
            sound::play(if won { sound::WIN } else { sound::PLACE });
        }
    }

    fn let_tablet_play(&self) {
        if !self.game.borrow().tablets_turn() {
            return;
        }
        let round = self.round.get();
        self.later(450, move |play| {
            if play.round.get() != round || !play.game.borrow().tablets_turn() {
                return;
            }
            let mut random = play.random.borrow_mut();
            let square = {
                let game = play.game.borrow();
                choose(&game.board, Mark::O, game.level, &mut || random.next())
            };
            if let Some(square) = square {
                play.put(square);
            }
        });
    }

    fn show(&self) {
        let game = self.game.borrow();
        let over = end(&game.board);
        let line = if let Some(End::Won(_, line)) = over { line.to_vec() } else { Vec::new() };
        for (index, (square, mark)) in self.squares.iter().zip(game.board).enumerate() {
            square.set_button_text(mark.map_or("", Mark::text));
            square.set_class("x", mark == Some(Mark::X));
            square.set_class("o", mark == Some(Mark::O));
            square.set_class("won", line.contains(&index));
        }
        self.status.set_text(match (over, game.alone, game.turn) {
            (Some(End::Draw), ..) => "It's a draw",
            (Some(End::Won(Mark::X, _)), true, _) => "You win!",
            (Some(End::Won(Mark::O, _)), true, _) => "The tablet wins",
            (Some(End::Won(Mark::X, _)), false, _) => "Player 1 (X) wins!",
            (Some(End::Won(Mark::O, _)), false, _) => "Player 2 (O) wins!",
            (None, true, Mark::X) => "Your move",
            (None, true, Mark::O) => "The tablet is thinking…",
            (None, false, Mark::X) => "Player 1 (X), your move",
            (None, false, Mark::O) => "Player 2 (O), your move",
        });
        for (label, number) in self.numbers.iter().zip(game.score()) {
            label.set_text(&number.to_string());
        }
        let names = if game.alone { ["You (X)", "Draws", "Tablet (O)"] } else { ["Player 1 (X)", "Draws", "Player 2 (O)"] };
        for (label, name) in self.names.iter().zip(names) {
            label.set_text(name);
        }
        self.levels.show(game.alone);
        for (look, _) in LOOKS {
            self.page.set_class(look, game.look == look);
        }
    }

    /// The board as large as it can be: beside the buttons on a wide screen, and above them on an upright one
    fn fit(&self) {
        let (width, height) = (self.room.width(), self.room.height());
        if width == 0 || height == 0 {
            return;
        }
        let wide = width > height;
        let board = if wide { (height - 40).min(width - 380) } else { (width - 40).min(height * 3 / 5) };
        let size = ((board - 2 * SPACE) / 3).clamp(56, 230);
        if self.size.replace(size) != size {
            self.sizes.load(&format!(".ttt button.square label {{ font-size: {}px; }}", size * 6 / 10));
            for square in &self.squares {
                square.clone().size(size, size);
            }
        }
        self.both.set_across(wide);
    }
}

fn choices(title: &str, options: &[(&'static str, &str)], chosen: &str, call: impl Fn(&'static str) + 'static) -> Object {
    let row = gtk::app::wrapping_row(8).class("choices");
    Choices::new(&row, options, chosen, call);
    gtk::column(6).with(&gtk::label(title).class("heading").left()).with(&row)
}

fn fill() -> Object {
    let mut game = Game::from_saved(&saved(NAME));
    if end(&game.board).is_some() {
        game.restart();
    }
    let play = Rc::new_cyclic(|me: &Weak<Play>| {
        let call = |change: fn(&mut Game, &'static str)| {
            let me = me.clone();
            move |chosen| {
                if let Some(play) = me.upgrade() {
                    play.change(|game| change(game, chosen));
                    play.restart();
                }
            }
        };
        let level = match game.level {
            Level::Easy => "easy",
            Level::Medium => "medium",
            Level::Hard => "hard",
        };
        let levels = choices("Level", &[("easy", "Easy"), ("medium", "Medium"), ("hard", "Hard")], level, call(|game, chosen| {
            game.level = match chosen {
                "easy" => Level::Easy,
                "hard" => Level::Hard,
                _ => Level::Medium,
            };
        }));
        let players = [("one", "Against the tablet"), ("two", "Two players")];
        let players = choices("Players", &players, if game.alone { "one" } else { "two" }, call(|game, chosen| game.alone = chosen == "one"));
        let begins = [("x", "X"), ("o", "O")];
        let begins = choices("Who begins", &begins, if game.o_begins { "o" } else { "x" }, call(|game, chosen| game.o_begins = chosen == "o"));
        let looks = me.clone();
        let look = LOOKS.iter().map(|(id, _)| *id).find(|id| *id == game.look).unwrap_or(THEME.0);
        game.look = look.into();
        let looks = choices("Colors", &LOOKS, look, move |chosen| {
            if let Some(play) = looks.upgrade() {
                play.change(|game| game.look = chosen.into());
                play.show();
            }
        });

        let new_game = gtk::button("New game").class("suggested-action");
        let online = gtk::button("Play online");
        let first = gtk::app::wrapping_row(8).class("choices").wrap(&new_game).wrap(&online);
        let numbers = [(); 3].map(|()| gtk::label("0").class("number"));
        let names = [(); 3].map(|()| gtk::label(""));
        let scores = gtk::row(8).even();
        for (number, name) in numbers.iter().zip(&names) {
            let _ = scores.clone().with(&gtk::column(2).class("cell").with(number).with(name));
        }
        let status = gtk::label("").class("status").wrapped();
        let side = gtk::column(16).with(&status).with(&scores).with(&first).with(&players).with(&levels).with(&begins).with(&looks);
        let side = gtk::column_scroller(&side.margins(16, 16, 16)).hexpand().vexpand();

        let squares: Vec<Object> = (0..9).map(|_| gtk::button("").class("square")).collect();
        let board = gtk::column(SPACE).margins(20, 20, 20).halign(gtk::Align::Center).valign(gtk::Align::Center);
        for line in squares.chunks(3) {
            let row = line.iter().fold(gtk::row(SPACE), |row, square| row.with(square));
            let _ = board.clone().with(&row);
        }
        let both = gtk::row(0).with(&board).with(&side);
        let room = gtk::app::area().hexpand().vexpand();
        let page = gtk::overlay(&room).class("play").class("ttt");
        page.add_overlay(&both);
        for (index, square) in squares.iter().enumerate() {
            let me = me.clone();
            app::on_click(square.clone(), move || {
                if let Some(play) = me.upgrade() {
                    play.tapped(index);
                }
            });
        }
        let again = me.clone();
        app::on_click(new_game, move || {
            if let Some(play) = again.upgrade() {
                play.restart();
            }
        });
        // The web version plays over the internet. The first tap downloads it.
        app::on_click(online, || spawn(&["/usr/local/bin/ashlar-webapp", "run", "tic-tac-toe-online"]));
        Play {
            me: me.clone(),
            game: RefCell::new(game),
            random: RefCell::new(Random::new()),
            round: Cell::new(0),
            page,
            both,
            room,
            squares,
            status,
            numbers,
            names,
            levels,
            sizes: Style::new(811),
            size: Cell::new(0),
        }
    });
    let fit = play.clone();
    play.room.on("resize", move |_| {
        // Sizes cannot change while GTK is giving them out.
        fit.later(0, Play::fit);
        true
    });
    play.show();
    play.let_tablet_play();
    play.page.clone()
}

pub fn run() -> Result<(), String> {
    open(ID, "Tic-Tac-Toe", (960, 700), |_| fill())
}
