//! The menu that a right click, or a finger that stays, opens on a program or place in Start. It is drawn inside of the
//! same window, looks like the menu of the desktop, and is as high as it has to be.

use crate::gtk::{self, Align, Object, Screen, Style};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

const WIDTH: i32 = 250;
const ROW: i32 = 40;

thread_local!(static STYLE: Style = {
    let style = Style::new(600);
    style.load(include_str!("taskbar.css"));
    style
});

pub struct RowMenu {
    me: Weak<RowMenu>,
    /// Covers the whole screen. Belongs on top of what the window shows.
    pub layer: Object,
    card: RefCell<Option<Object>>,
    showing: Cell<bool>,
}

impl Screen for RowMenu {
    fn me(&self) -> &Weak<RowMenu> {
        &self.me
    }
}

/// One line: its symbol, its words, and what it does. None is a line between them.
pub type Line = Option<(&'static str, String, Box<dyn Fn()>)>;

/// Where the menu begins, so that all of it can be seen
fn top(at: i32, height: i32, room: i32) -> i32 {
    at.min(room - height - 8).max(8)
}

impl RowMenu {
    pub fn new() -> Rc<RowMenu> {
        STYLE.with(|_| ());
        let outside = gtk::column(0);
        let menu = Rc::new_cyclic(|me| RowMenu { me: me.clone(), layer: gtk::overlay(&outside), card: RefCell::default(), showing: Cell::new(false) });
        for tap in [gtk::click_gesture(), gtk::right_click_gesture()] {
            tap.on("released", menu.handler(|menu, _| {
                menu.close();
            }));
            outside.add_controller(tap);
        }
        menu.layer.show(false);
        menu
    }

    /// False if it was not open.
    pub fn close(&self) -> bool {
        self.layer.show(false);
        self.showing.replace(false)
    }

    /// Opens it at this place of the layer.
    pub fn open(&self, name: &str, lines: Vec<Line>, (x, y): (i32, i32), room: (i32, i32)) {
        let height = lines.iter().map(|line| if line.is_some() { ROW } else { 11 }).sum::<i32>() + 50;
        let mut rows = gtk::column(2).size(WIDTH, -1).with(&gtk::label(name).class("flyout-title").left().cut_off().margins(4, 10, 4));
        for line in lines {
            let Some((icon, text, call)) = line else {
                rows = rows.with(&gtk::separator().margins(4, 6, 4));
                continue;
            };
            let words = gtk::row(12).with(&gtk::icon_or(icon, 18, "")).with(&gtk::label(&text).left().cut_off().hexpand());
            let button = gtk::button_with(&words).class("flyout-link").class("desk-row");
            self.on_click(&button, move |menu| {
                menu.close();
                call();
            });
            rows = rows.with(&button);
        }
        let card = gtk::column(0).class("prism-flyout-card").class("desk-menu").halign(Align::Start).valign(Align::Start).with(&rows);
        // The glass alone would show the names of the programs behind it.
        let back = gtk::column(0).class("row-menu-back").halign(Align::Start).valign(Align::Start).with(&card);
        let back = back.margins(top(y, height, room.1), 0, 0).left_margin(x.min(room.0 - WIDTH - 24).max(8));
        if let Some(old) = self.card.replace(Some(back.clone())) {
            self.layer.remove_overlay(&old);
        }
        self.layer.add_overlay(&back);
        self.layer.show(true);
        self.showing.set(true);
    }
}

#[cfg(test)]
mod tests {
    use super::top;

    #[test]
    fn all_of_the_menu_is_on_the_screen() {
        assert_eq!([top(100, 300, 800), top(700, 300, 800), top(700, 900, 800)], [100, 492, 8]);
    }
}
