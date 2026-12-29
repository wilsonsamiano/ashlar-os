//! The rules of Tic-Tac-Toe, and the tablet as a player. The window is in bin/ashlar-play/tictactoe.rs.

use crate::json::{Json, object};

pub const LINES: [[usize; 3]; 8] =
    [[0, 1, 2], [3, 4, 5], [6, 7, 8], [0, 3, 6], [1, 4, 7], [2, 5, 8], [0, 4, 8], [2, 4, 6]];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    X,
    O,
}

impl Mark {
    pub fn other(self) -> Mark {
        if self == Mark::X { Mark::O } else { Mark::X }
    }
    pub fn text(self) -> &'static str {
        if self == Mark::X { "X" } else { "O" }
    }
}

pub type Board = [Option<Mark>; 9];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    Won(Mark, [usize; 3]),
    Draw,
}

/// How the game ended, if it did
pub fn end(board: &Board) -> Option<End> {
    let won = LINES.iter().find_map(|line| {
        let mark = board[line[0]]?;
        line.iter().all(|&cell| board[cell] == Some(mark)).then_some(End::Won(mark, *line))
    });
    won.or_else(|| board.iter().all(Option::is_some).then_some(End::Draw))
}

fn free(board: &Board) -> impl Iterator<Item = usize> + '_ {
    (0..9).filter(|&cell| board[cell].is_none())
}

/// What the position is worth for the player whose turn it is. A quick win is better than a late one.
fn worth(board: &mut Board, turn: Mark) -> i32 {
    match end(board) {
        Some(End::Draw) => return 0,
        Some(End::Won(..)) => return -10, // by the other one, with the last move
        None => {}
    }
    let mut best = -10;
    for cell in 0..9 {
        if board[cell].is_none() {
            board[cell] = Some(turn);
            best = best.max(-worth(board, turn.other()));
            board[cell] = None;
        }
    }
    best - best.signum()
}

/// All moves that are as good as any
fn best_moves(board: &Board, turn: Mark) -> Vec<usize> {
    let mut board = *board;
    let cells: Vec<usize> = free(&board).collect();
    let worths: Vec<i32> = cells
        .iter()
        .map(|&cell| {
            board[cell] = Some(turn);
            let worth = -worth(&mut board, turn.other());
            board[cell] = None;
            worth
        })
        .collect();
    let best = worths.iter().max().copied().unwrap_or_default();
    cells.into_iter().zip(worths).filter(|(_, worth)| *worth == best).map(|(cell, _)| cell).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Easy,
    Medium,
    Hard,
}

/// Where the tablet plays. `random` gives numbers from 0 up to 1. None when the board is full.
pub fn choose(board: &Board, turn: Mark, level: Level, random: &mut dyn FnMut() -> f64) -> Option<usize> {
    let thinks = match level {
        Level::Easy => false,
        Level::Medium => random() < 0.6,
        Level::Hard => true,
    };
    let cells = if thinks { best_moves(board, turn) } else { free(board).collect() };
    cells.get((random() * cells.len() as f64) as usize).copied()
}

/// Everything that is kept for the next time
#[derive(Clone, PartialEq, Debug)]
pub struct Game {
    pub board: Board,
    pub turn: Mark,
    pub alone: bool,
    pub level: Level,
    /// O begins: the tablet, or the second player
    pub o_begins: bool,
    pub look: String,
    /// X, draws, O: against the tablet, and between two players
    pub scores: [[u32; 3]; 2],
}

impl Default for Game {
    fn default() -> Self {
        let look = "theme".into();
        Game { board: [None; 9], turn: Mark::X, alone: true, level: Level::Medium, o_begins: false, look, scores: [[0; 3]; 2] }
    }
}

impl Game {
    pub fn restart(&mut self) {
        self.board = [None; 9];
        self.turn = if self.o_begins { Mark::O } else { Mark::X };
    }

    /// Puts the mark of whose turn it is there. False if that can't be done.
    pub fn play(&mut self, cell: usize) -> bool {
        if self.board[cell].is_some() || end(&self.board).is_some() {
            return false;
        }
        self.board[cell] = Some(self.turn);
        self.turn = self.turn.other();
        let score = &mut self.scores[usize::from(!self.alone)];
        match end(&self.board) {
            Some(End::Won(Mark::X, _)) => score[0] += 1,
            Some(End::Draw) => score[1] += 1,
            Some(End::Won(Mark::O, _)) => score[2] += 1,
            None => {}
        }
        true
    }

    pub fn tablets_turn(&self) -> bool {
        self.alone && self.turn == Mark::O && end(&self.board).is_none()
    }

    pub fn score(&self) -> [u32; 3] {
        self.scores[usize::from(!self.alone)]
    }

    pub fn saved(&self) -> Json {
        let board: String = self.board.iter().map(|mark| mark.map_or(".", Mark::text)).collect();
        let scores: Vec<String> = self.scores.iter().flatten().map(u32::to_string).collect();
        let level = match self.level {
            Level::Easy => "easy",
            Level::Medium => "medium",
            Level::Hard => "hard",
        };
        object([
            ("board", board.as_str().into()),
            ("turn", self.turn.text().into()),
            ("alone", self.alone.into()),
            ("level", level.into()),
            ("o_begins", self.o_begins.into()),
            ("look", self.look.as_str().into()),
            ("scores", scores.join(" ").as_str().into()),
        ])
    }

    /// What cannot be read is as in a new game.
    pub fn from_saved(saved: &Json) -> Game {
        let mut game = Game::default();
        let mark = |letter| match letter {
            'X' => Some(Mark::X),
            'O' => Some(Mark::O),
            _ => None,
        };
        for (cell, letter) in game.board.iter_mut().zip(saved.text("board").chars()) {
            *cell = mark(letter);
        }
        game.turn = saved.text("turn").chars().next().and_then(mark).unwrap_or(Mark::X);
        game.alone = saved.flag("alone", true);
        game.level = match saved.text("level") {
            "easy" => Level::Easy,
            "hard" => Level::Hard,
            _ => Level::Medium,
        };
        game.o_begins = saved.flag("o_begins", false);
        if !saved.text("look").is_empty() {
            game.look = saved.text("look").into();
        }
        for (score, number) in game.scores.iter_mut().flatten().zip(saved.text("scores").split(' ')) {
            *score = number.parse().unwrap_or(0);
        }
        game
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(text: &str) -> Board {
        Game::from_saved(&object([("board", text.into())])).board
    }

    #[test]
    fn it_knows_when_a_game_is_over() {
        assert_eq!(end(&board("XXXOO....")), Some(End::Won(Mark::X, [0, 1, 2])));
        assert_eq!(end(&board("XXOXOXO..")), Some(End::Won(Mark::O, [2, 4, 6])));
        assert_eq!(end(&board("XOXXOOOXX")), Some(End::Draw));
        assert_eq!(end(&board("XO.......")), None);
    }

    #[test]
    fn it_wins_and_defends() {
        assert_eq!(best_moves(&board("OO.XX...."), Mark::O), [2]);
        assert_eq!(best_moves(&board("XX.O....."), Mark::O), [2]);
        // A win now, not one move later
        assert_eq!(best_moves(&board("O.OX.X..X"), Mark::O), [1]);
    }

    /// Plays every game that is possible against it.
    fn never_loses(game: &mut Board, turn: Mark) {
        match end(game) {
            Some(End::Won(mark, _)) => return assert_eq!(mark, Mark::O),
            Some(End::Draw) => return,
            None => {}
        }
        let cells = if turn == Mark::O { best_moves(game, turn) } else { free(game).collect() };
        for cell in cells {
            game[cell] = Some(turn);
            never_loses(game, turn.other());
            game[cell] = None;
        }
    }

    #[test]
    fn hard_is_unbeatable() {
        never_loses(&mut [None; 9], Mark::X);
        never_loses(&mut [None; 9], Mark::O);
    }

    #[test]
    fn scores_count_once_and_everything_is_saved() {
        let mut game = Game { alone: false, look: "camo".into(), level: Level::Hard, o_begins: true, ..Game::default() };
        game.restart();
        for cell in [0, 3, 1, 4, 2] {
            assert!(game.play(cell));
        }
        assert!(!game.play(8) && !game.play(0));
        assert_eq!(game.scores, [[0, 0, 0], [0, 0, 1]]);
        assert_eq!(Game::from_saved(&Json::parse(&game.saved().to_string()).unwrap()), game);
        assert_eq!(Game::from_saved(&Json::parse("{}").unwrap()), Game::default());
    }

    #[test]
    fn easy_plays_anywhere_free() {
        let full = board("XOXXOOOXX");
        assert_eq!(choose(&full, Mark::X, Level::Easy, &mut || 0.99), None);
        assert_eq!(choose(&board("XO......."), Mark::X, Level::Easy, &mut || 0.99), Some(8));
    }
}
