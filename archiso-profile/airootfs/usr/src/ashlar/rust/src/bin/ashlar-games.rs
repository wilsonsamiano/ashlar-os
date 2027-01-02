//! ashlar-games — starts and updates Brightguard and Ember OS. How is in ../games.rs.
//!
//!   ashlar-games launch brightguard|ember [--follow|--landscape|--portrait|--transform 90|270]
//!   ashlar-games update [brightguard|ember]
//!   ashlar-games status
//!
//! They follow the screen as it is turned. --portrait and --transform hold it upright instead, for controllers that the
//! tablet slides into, and keep the gestures at the edges out of the game until it was closed.

use ashlar_native::apps::removed_apps;
use ashlar_native::games::{Game, Places, turn};
use std::process::ExitCode;

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let places = Places::default();
    match words[..] {
        ["status", ..] => print!("{}", places.status()),
        ["update", ref games @ ..] => return ExitCode::from(u8::from(!places.update_all(games, &removed_apps()))),
        ["launch", game, ref more @ ..] => {
            let Some(game) = Game::named(game) else {
                eprintln!("ashlar-games: there is no game named {game}");
                return ExitCode::FAILURE;
            };
            let launcher = if words[1] == "brightguard" { "ashlar-brightguard" } else { "ashlar-emberos" };
            if !ashlar_native::guard::may_start(launcher) {
                return ExitCode::FAILURE;
            }
            return ExitCode::from(places.launch(game, &turn(more)));
        }
        _ => {
            println!("Usage: ashlar-games launch <brightguard|ember> [--follow|--landscape|--portrait|--transform 90|270] | update | status");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
