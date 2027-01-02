//! The page with the name and the picture of the account

use crate::app::{fact, group, main_button, note, title};
use crate::gtk::{self, Object, app as window};
use crate::pages::page;
use ashlar_native::accounts::{PICTURES, Person, picture_file};
use std::cell::Cell;
use std::process::{Command, Stdio};
use std::rc::Rc;

/// The user of Linux. It never changes, as folders and settings are named after it.
const USER: &str = "ashlar";

/// Changes the account, which an administrator has to allow: this waits for the PIN. The answer is a sentence when it
/// did not work.
fn change(what: &str, to: &str) -> Result<(), String> {
    let done = Command::new("sudo").args(["/usr/local/bin/ashlar-account", what, USER, to]).stdin(Stdio::null()).output();
    let done = done.map_err(|error| error.to_string())?;
    let says = String::from_utf8_lossy(&done.stderr);
    match says.lines().last() {
        _ if done.status.success() => Ok(()),
        // What `sudo` says is not for everybody.
        Some(line) if !line.starts_with("sudo") => Err(line.into()),
        _ => Err("Nothing was changed.".into()),
    }
}

pub fn account() -> Object {
    let me = Person::me();
    let state = note("Shown on Home, in Start and on the lock screen");
    let busy = Rc::new(Cell::new(false));
    // Asks for the PIN, and tells whether it worked.
    let save = {
        let state = state.clone();
        Rc::new(move |what: &'static str, to: String, then: Box<dyn Fn(bool)>| {
            if busy.replace(true) {
                return;
            }
            state.set_text("Waiting for your PIN or face…");
            let (state, busy) = (state.clone(), busy.clone());
            gtk::in_background(move || change(what, &to), move |result| {
                busy.set(false);
                state.set_text(result.as_ref().map_or_else(|error| error.as_str(), |()| "Saved ✓"));
                then(result.is_ok());
            });
        })
    };

    let name = gtk::text_field("Your name").hexpand();
    name.type_in(&me.name);
    let set = {
        let (name, save) = (name.clone(), save.clone());
        Rc::new(move || save("name", name.typed(), Box::new(|_| ())))
    };
    let enter = set.clone();
    name.on("activate", move |_| {
        enter();
        true
    });
    let names = gtk::row(8).with(&name).with(&main_button("Save", move || set()));

    let grid = window::grid(4, 8, 8);
    let tiles: Rc<Vec<(&'static str, Object)>> = Rc::new(PICTURES.iter().filter_map(|(id, title)| {
        let picture = gtk::icon(&picture_file(id)?.to_string_lossy(), 52)?;
        let tile = gtk::button_with(&picture).class("flat").class("person").tooltip(title).centered();
        grid.clone().cell(&tile);
        Some((*id, tile))
    }).collect());
    let mark = {
        let tiles = tiles.iter().map(|(id, tile)| (*id, tile.clone())).collect::<Vec<_>>();
        Rc::new(move |chosen: &str| tiles.iter().for_each(|(id, tile)| tile.set_class("chosen", *id == chosen)))
    };
    let chosen = me.picture.as_ref().and_then(|file| file.file_stem()).map(|id| id.to_string_lossy().into_owned());
    mark(chosen.as_deref().unwrap_or_default());
    for (id, tile) in tiles.iter() {
        let (id, save, mark) = (*id, save.clone(), mark.clone());
        crate::app::on_click(tile.clone(), move || {
            let mark = mark.clone();
            save("picture", id.into(), Box::new(move |worked| if worked { mark(id) }));
        });
    }
    page()
        .with(&title("Your Account"))
        .with(&group(&[
            &fact("Name", &gtk::column(8).with(&state).with(&names)),
            &fact("Picture", &grid),
            &fact(me.kind.title(), &note(me.kind.about())),
        ]))
}
