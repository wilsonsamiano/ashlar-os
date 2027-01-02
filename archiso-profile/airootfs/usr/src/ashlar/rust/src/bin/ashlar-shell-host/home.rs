//! Home: flat square tiles, and all apps on a second page below them.
//!
//!   - Swipe up, or tap the arrow, for all apps from A to Z, where apps can be pinned to Home.
//!   - Hold a tile and move it, and the others make room. Or tap Arrange first: then each tile also has a corner that
//!     changes its size and a cross that removes it, and there is a button that puts them all in order.
//!   - A right click on a tile, a tap on it while tiles are arranged, or holding an app on the second page uninstalls it.
//!   - Nothing is built again for that, so the page stays where it is.
//!   - The tiles are in tiles.json, which the App Store writes too.

use crate::cover;
use crate::gtk::{self, Align, Layer, Object, Screen, Style};
use crate::uninstall::Uninstaller;
use ashlar_native::accounts::Person;
use ashlar_native::apps::{self, App, Icons};
use ashlar_native::json::Json;
use ashlar_native::network::{Network, network};
use ashlar_native::theme;
use ashlar_native::tiles::{self, GAP, UNIT, length};
use ashlar_native::{home, spawn_shell};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::rc::{Rc, Weak};

const ESCAPE: u32 = 0xff1b;

// GtkPositionType, the edge at which the user tries to scroll on
const TOP: i32 = 2;
const BOTTOM: i32 = 3;

/// One app on the second page
struct Row {
    app: usize,
    widget: Object,
    pin: Object,
}

/// A tile on the screen. They are in the same order as in the file.
struct Shown {
    /// Its number, for its color and its buttons. It stays when the tile moves.
    key: u32,
    widget: Object,
    marks: Option<[Object; 2]>,
    column: usize,
    at: (f64, f64),
    goal: (f64, f64),
}

#[derive(Clone, Copy, PartialEq)]
enum Hold {
    /// The tile follows the finger, which is this far from its corner.
    Move(f64, f64),
    /// The corner follows the finger. The tile began here, and the finger is this far from its end.
    Size { from: (f64, f64), off: (f64, f64), pulled: bool },
}

/// The tile under the finger
#[derive(Clone, Copy)]
struct Held {
    key: u32,
    hold: Hold,
    /// The half cell it was over when the others made room the last time
    over: (i32, i32),
}

/// How much of a tile, from its bottom right corner, changes its size
const CORNER: f64 = 40.0;

struct AppList {
    apps: Vec<App>,
    icons: Icons,
    rows: OnceCell<Vec<Row>>,
    /// The ids of those that were uninstalled since Home is open
    gone: RefCell<HashSet<String>>,
}

pub struct Home {
    /// For the functions that GTK keeps, which must not keep Home itself
    me: Weak<Home>,
    window: Object,
    content: Object,
    heading: Object,
    arrange: Object,
    organize: Object,
    undo: Object,
    /// Is hidden while the tiles are arranged, for the buttons that belong to that
    usual_buttons: RefCell<Vec<Object>>,
    search: Object,
    network_icon: Object,
    network_name: Object,
    pages: Object,
    grid: Object,
    tiles_page: Object,
    apps_page: Object,
    apps_box: Object,
    arrow: Object,
    hint: Object,
    screen: Option<(Object, Cell<usize>)>,
    tiles: RefCell<Vec<Json>>,
    shown: RefCell<Vec<Shown>>,
    next_key: Cell<u32>,
    /// Counts how often the tiles began to move
    round: Cell<u32>,
    /// How many rows the tiles take
    rows: Cell<usize>,
    held: Cell<Option<Held>>,
    /// Where the finger is: across the grid, and down from the top of the page, which can scroll below it
    finger: Cell<(f64, f64)>,
    /// The finger that is down has moved a tile, so it does not also turn the page.
    used: Cell<bool>,
    /// The tiles before each change since Arrange
    before: RefCell<Vec<Vec<Json>>>,
    list: AppList,
    uninstaller: Rc<Uninstaller>,
    showing_apps: Cell<bool>,
    leaving: Cell<bool>,
    on_closed: Box<dyn Fn()>,
}

thread_local! {
    /// The sheet of Home, and that with the colors and pictures of the tiles
    static STYLES: (Style, Style) = (Style::new(600), Style::new(801));
    /// What the sheet of Home has been loaded with
    static BACKGROUND: RefCell<String> = RefCell::default();
}

impl Screen for Home {
    fn me(&self) -> &Weak<Home> {
        &self.me
    }
}

/// Open windows are reached from the bottom edge, or from the touchpad while the cover is on.
fn home_hint() -> &'static str {
    if cover::keyboard_away() {
        "Swipe up (or tap ↑): All apps  •  From the right edge: Menu  •  From the bottom edge, up & hold: Open windows"
    } else {
        "Swipe up (or tap ↑): All apps  •  From the right edge: Menu  •  3 fingers up on the touchpad: Open windows"
    }
}

impl Home {
    /// `on_closed` is called when it wants to go. It is gone from the screen once nobody keeps it.
    pub fn open(search: bool, on_closed: impl Fn() + 'static) -> Option<Rc<Home>> {
        if !gtk::start() {
            return None;
        }
        load_style();
        let apps = apps::installed_apps();
        let icons = Icons::of_apps(&apps);
        let grid = gtk::fixed().halign(Align::Start).valign(Align::Start);
        let apps_box = gtk::column(6);
        let tiles_page = gtk::scroller(&grid, true).vexpand();
        let apps_page = gtk::scroller(&apps_box, false).vexpand();
        let home = Rc::new_cyclic(|me| Home {
            me: me.clone(),
            window: gtk::screen_window("Ashlar Home", "ashlar-home", Layer::Top).above_taskbar().class("ashlar-home-bg"),
            content: gtk::column(18).class("ashlar-stage").margins(38, 44, 24),
            heading: gtk::label("").class("ashlar-title").left().hexpand(),
            arrange: gtk::toggle_button("Arrange").class("tile-btn"),
            organize: gtk::button("Organize").class("tile-btn").tooltip("Puts what belongs together side by side"),
            undo: gtk::button("Undo").class("tile-btn"),
            usual_buttons: RefCell::default(),
            search: gtk::search_field("Search apps…").class("tile-search"),
            network_icon: gtk::icon(Network::Offline.icon(), 16).unwrap_or_else(|| gtk::label("")),
            network_name: gtk::label("Wi-Fi…").cut_off().at_most(16),
            pages: gtk::pages(&[&tiles_page, &apps_page]).hexpand().vexpand(),
            grid,
            tiles_page,
            apps_page,
            apps_box,
            arrow: gtk::button("").class("ashlar-circle-arrow"),
            hint: gtk::label("").class("ashlar-hint").wrapped().left().hexpand(),
            screen: gtk::monitor().map(|screen| (screen, Cell::new(0))),
            tiles: RefCell::new(tiles::load(&apps::removed_apps())),
            shown: RefCell::default(),
            next_key: Cell::new(0),
            round: Cell::new(0),
            rows: Cell::new(1),
            held: Cell::new(None),
            finger: Cell::default(),
            used: Cell::new(false),
            before: RefCell::default(),
            list: AppList { apps, icons, rows: OnceCell::new(), gone: RefCell::default() },
            uninstaller: {
                let me = me.clone();
                Uninstaller::new(move || {
                    if let Some(home) = me.upgrade() {
                        home.app_uninstalled();
                    }
                })
            },
            showing_apps: Cell::new(search),
            leaving: Cell::new(false),
            on_closed: Box::new(on_closed),
        });
        home.build();
        home.listen();
        home.show_tiles();
        home.glide_in();
        home.page_changed(search);
        home.window.present();
        home.refresh_network();

        home.later(1, |home| home.content.set_class("ashlar-stage-in", true));
        if search {
            home.app_rows();
            home.later(60, |home| {
                home.pages.go_to_page(1, false);
                home.type_to_search();
            });
        } else {
            // Not needed for the first picture, so Home does not wait for it.
            home.later(450, |home| {
                home.app_rows();
            });
        }
        Some(home)
    }

    fn build(&self) {
        let symbol = |file: &str, size| gtk::icon(&format!("/usr/share/ashlar/icons/{file}"), size);
        let small = |file: &str, otherwise: &str| {
            gtk::button_with(&symbol(file, 17).unwrap_or_else(|| gtk::label(otherwise))).class("tile-btn")
        };
        let wifi = gtk::row(6).with(&self.network_icon).with(&self.network_name);
        let wifi = gtk::button_with(&wifi).class("tile-btn").tooltip("Wi-Fi settings");
        self.on_click(&wifi, |home| home.launch("/usr/local/bin/ashlar-settings --wifi"));
        let find = small("rail-search.svg", "🔍");
        self.on_click(&find, |home| {
            home.go_to(true);
            home.type_to_search();
        });
        let user = gtk::row(6);
        let me = Person::me();
        let picture = me.picture.and_then(|file| gtk::icon(&file.to_string_lossy(), 22)).or_else(|| symbol("sys-user.svg", 16));
        let user = picture.iter().fold(user, |user, icon| user.with(icon));
        let user = gtk::button_with(&user.with(&gtk::label(&me.name))).class("tile-btn");
        let user = user.tooltip("Lock Screen");
        self.on_click(&user, |home| home.launch("/usr/local/bin/ashlar-lock"));
        let power = small("sys-power.svg", "⏻").class("ends");
        self.on_click(&power, |home| home.launch("/usr/local/bin/ashlar-rail controls"));

        let header = symbol("ashlar-logo.svg", 34).iter().fold(gtk::row(12), |header, logo| header.with(logo));
        let header = header.with(&self.heading).with(&wifi).with(&self.undo).with(&self.organize);
        let header = header.with(&self.arrange).with(&find).with(&user).with(&power);
        self.usual_buttons.replace(vec![wifi, find, user, power]);
        self.show_buttons();
        let footer = gtk::row(14).with(&self.arrow).with(&self.hint);
        for part in [&header, &self.search, &footer] {
            let swipe = gtk::drag_gesture();
            swipe.on("drag-end", self.handler(|home, values| {
                let (x, y) = (values[1].double(), values[2].double());
                if y.abs() > 45.0 && y.abs() > x.abs() {
                    home.go_to(y < 0.0);
                }
            }));
            part.add_controller(swipe);
        }
        let mut content = self.content.clone().with(&header).with(&self.search);
        if Path::new("/run/archiso").exists() {
            content = content.with(&self.install_banner());
        }
        let whole = gtk::overlay(&content.with(&self.pages).with(&footer));
        whole.add_overlay(&self.uninstaller.layer);
        self.window.set_child(&whole);
    }

    /// Only when AshlarOS runs from a USB stick
    fn install_banner(&self) -> Object {
        let text = "You are running AshlarOS from USB. Nothing you change is kept until you install it.";
        let install = gtk::button("Install AshlarOS").class("install-banner-btn").valign(Align::Center);
        self.on_click(&install, |home| home.launch("/usr/local/bin/ashlar-installer"));
        gtk::row(16).class("install-banner").with(&gtk::label(text).left().wrapped().hexpand()).with(&install)
    }

    fn listen(&self) {
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| {
            let escape = values[1].uint() == ESCAPE;
            if let Some(home) = me.upgrade().filter(|home| escape && !home.uninstaller.close()) {
                if home.arrange.is_on() { home.arrange.turn(false) } else { home.leave() }
            }
            escape
        });
        self.window.add_controller(keys);
        self.arrange.on("toggled", self.handler(|home, _| home.arranging_changed()));
        self.on_click(&self.organize, Home::organize);
        self.on_click(&self.undo, Home::undo);
        self.follow_fingers();
        self.search.on("search-changed", self.handler(|home, _| home.filter_apps()));
        self.on_click(&self.arrow, |home| home.go_to(!home.showing_apps.get()));
        self.pages.on("page-changed", self.handler(|home, values| home.page_changed(values[1].uint() == 1)));
        self.turn_at_the_end(&self.tiles_page, true);
        self.turn_at_the_end(&self.apps_page, false);
        if let Some((screen, handler)) = &self.screen {
            handler.set(screen.on("notify::geometry", self.handler(|home, _| home.make_room())));
        }
        self.every(5000, Home::refresh_network);
    }

    /// Scrolling on at the end of the tiles goes to the apps, and at the top of the apps to the tiles.
    fn turn_at_the_end(&self, scroller: &Object, to_apps: bool) {
        let edge = if to_apps { BOTTOM } else { TOP };
        scroller.on("edge-overshot", self.handler(move |home, values| {
            if values[1].enumeration() == edge && home.showing_apps.get() != to_apps && !home.arrange.is_on() {
                home.go_to(to_apps);
            }
        }));
        let swipe = gtk::first(gtk::drag_gesture());
        let at_edge = Rc::new(Cell::new(false));
        let began_at_edge = at_edge.clone();
        swipe.on("drag-begin", self.handler(move |home, _| {
            let page = if to_apps { &home.tiles_page } else { &home.apps_page };
            let (down, most) = page.scrolled();
            let end = if to_apps { down >= most - 4.0 } else { down <= 4.0 };
            began_at_edge.set(end && !home.arrange.is_on() && home.showing_apps.get() != to_apps);
        }));
        swipe.on("drag-end", self.handler(move |home, values| {
            let (x, y) = (values[1].double(), values[2].double());
            let far = y.abs() > 55.0 && y.abs() > x.abs() * 1.15;
            if at_edge.get() && far && !home.used.get() && (y < 0.0) == to_apps {
                home.go_to(to_apps);
            }
        }));
        scroller.add_controller(swipe);
    }

    /// The keyboard cover was attached or taken off.
    pub fn cover_changed(&self) {
        if !self.showing_apps.get() {
            self.hint.set_text(home_hint());
        }
    }

    // ---- The two pages

    fn go_to(&self, apps: bool) {
        self.app_rows();
        self.pages.go_to_page(u32::from(apps), true);
        self.page_changed(apps);
    }

    /// Brings everything around the pages in line with the one that is showing.
    fn page_changed(&self, apps: bool) {
        self.showing_apps.set(apps);
        self.heading.set_text(if apps { "Apps" } else { "Ashlar" });
        self.arrow.set_button_text(if apps { "↓" } else { "↑" });
        self.arrow.set_tooltip(if apps { "Back to Home" } else { "All Apps" });
        self.hint.set_text(if apps {
            "Swipe down (or tap ↓): Back to Home  •  Type to search apps  •  Hold an app: Uninstall it"
        } else {
            home_hint()
        });
        self.search.show(apps);
        self.arrange.show(!apps);
        if apps {
            self.arrange.turn(false);
        } else {
            self.apps_page.scroll_to_top();
        }
    }

    fn type_to_search(&self) {
        self.search.focus();
        spawn_shell("/usr/local/bin/keyboardpop show");
    }

    fn refresh_network(&self) {
        self.work(network, |home, network| {
            home.network_icon.set_icon(network.icon());
            home.network_name.set_text(match &network {
                Network::Wifi(name) => name,
                Network::Wired => "Wired network",
                Network::Offline => "Connect Wi-Fi",
            });
        });
    }

    // ---- Going away

    fn launch(&self, command: &str) {
        spawn_shell(&tiles::with_taskbar(command));
        self.leave();
    }

    /// Fades out quickly and closes.
    fn leave(&self) {
        if !self.leaving.replace(true) {
            self.content.set_class("ashlar-stage-in", false);
            self.content.set_class("ashlar-stage-out", true);
            self.later(145, |home| (home.on_closed)());
        }
    }

    // ---- Tiles

    /// Makes all tiles, each at its place.
    fn show_tiles(&self) {
        for old in self.shown.take() {
            self.grid.remove(&old.widget);
        }
        self.held.set(None);
        for i in 0..self.tiles.borrow().len() {
            self.add_tile(i);
        }
        self.color_tiles();
        self.make_room();
        for tile in self.shown.borrow_mut().iter_mut() {
            tile.at = tile.goal;
            self.grid.place(&tile.widget, tile.at.0, tile.at.1, 1.0, 1.0);
        }
    }

    /// Makes the widget for the tile `i`.
    fn add_tile(&self, i: usize) {
        let key = self.next_key.get();
        self.next_key.set(key.wrapping_add(1));
        let tile = &self.tiles.borrow()[i];
        let widget = self.tile(key, tile, tiles::size(tile));
        self.grid.put(&widget, 0, 0);
        let mut shown = Shown { key, widget, marks: None, column: 0, at: (0.0, 0.0), goal: (0.0, 0.0) };
        if self.arrange.is_on() {
            self.mark(&mut shown);
        }
        self.shown.borrow_mut().insert(i, shown);
    }

    pub fn color_tiles(&self) {
        let (tiles, shown) = (self.tiles.borrow(), self.shown.borrow());
        let solid = theme::solid(theme::frost(&settings()), 0.24, 0.95);
        let colors: Vec<_> = shown.iter().zip(tiles.iter()).map(|(shown, tile)| tile_css(shown.key, tile, solid)).collect();
        STYLES.with(|(_, style)| style.load(&colors.join("\n")));
    }

    fn columns(&self) -> usize {
        tiles::columns(self.screen.as_ref().map_or(1280, |(screen, _)| gtk::width(screen)))
    }

    /// Works out where every tile belongs now, and lets them glide there.
    fn make_room(&self) {
        let sizes: Vec<_> = self.tiles.borrow().iter().map(tiles::size).collect();
        let columns = self.columns();
        let (places, rows) = tiles::arrange(&sizes, columns);
        for (shown, (column, row)) in self.shown.borrow_mut().iter_mut().zip(places) {
            shown.column = column;
            shown.goal = (position(column), position(row));
        }
        self.rows.set(rows);
        self.grid.clone().size(length(columns), length(rows));
        self.start_moving();
    }

    /// The tiles come in from the right, when Home opens. They must not change their size on the way: GTK then draws
    /// all text in many sizes, which takes more memory every time.
    fn glide_in(&self) {
        let round = self.new_round();
        let me = self.me.clone();
        let mut began = None;
        for tile in self.shown.borrow().iter() {
            tile.widget.set_opacity(0.0);
        }
        self.grid.on_frame(move || {
            let Some(home) = me.upgrade().filter(|home| home.round.get() == round) else { return false };
            let ms = gtk::frame_ms() - *began.get_or_insert_with(gtk::frame_ms);
            for tile in home.shown.borrow().iter() {
                let done = tiles::glide(ms, tile.column);
                home.grid.place(&tile.widget, tile.goal.0 + 48.0 * (1.0 - done), tile.goal.1, 1.0, 1.0);
                tile.widget.set_opacity(done);
            }
            !tiles::glided(ms)
        });
    }

    fn new_round(&self) -> u32 {
        self.round.set(self.round.get().wrapping_add(1));
        self.round.get()
    }

    /// Moves the tiles a bit with every frame, until all are at their places and no finger holds one.
    fn start_moving(&self) {
        let round = self.new_round();
        for tile in self.shown.borrow().iter() {
            tile.widget.set_opacity(1.0); // They may still have been on their way in.
        }
        let me = self.me.clone();
        let mut last = None;
        self.grid.on_frame(move || {
            let Some(home) = me.upgrade().filter(|home| home.round.get() == round) else { return false };
            let now = gtk::frame_ms();
            let ms = (now - last.replace(now).unwrap_or(now - 16.0)).clamp(1.0, 50.0);
            home.move_tiles(ms)
        });
    }

    fn move_tiles(&self, ms: f64) -> bool {
        let held = self.held.get();
        let bottom = f64::from(length(self.rows.get()));
        // Not for a tap on the corner of a tile that happens to be near the edge
        if held.is_some_and(|held| !matches!(held.hold, Hold::Size { pulled: false, .. })) {
            let height = f64::from(self.tiles_page.height());
            let down = self.tiles_page.scrolled().0;
            let further = tiles::scroll_speed(self.finger.get().1, height) * ms / 1000.0;
            if further != 0.0 {
                self.tiles_page.scroll_to((down + further).min(bottom - height).max(0.0));
                self.drag_on(0.0);
            }
        }
        let (x, y) = self.finger_on_grid();
        let mut moving = held.is_some();
        for tile in self.shown.borrow_mut().iter_mut() {
            let before = tile.at;
            match held {
                Some(Held { key, hold: Hold::Move(left, above), .. }) if key == tile.key => {
                    // Not beyond the last row: the page would grow with it.
                    let lowest = bottom - f64::from(tile.widget.height());
                    tile.at = (x - left, (y - above).min(lowest).max(0.0));
                }
                _ => tile.at = (tiles::follow(tile.at.0, tile.goal.0, ms), tiles::follow(tile.at.1, tile.goal.1, ms)),
            }
            if tile.at != before {
                self.grid.place(&tile.widget, tile.at.0, tile.at.1, 1.0, 1.0);
            }
            moving |= tile.at != tile.goal;
        }
        moving
    }

    fn tile(&self, key: u32, tile: &Json, size: tiles::Size) -> Object {
        let title = title(tile);
        let labelled = size.name != "small";
        let content = if cover(tile).is_some() {
            let content = gtk::column(0).vexpand().hexpand().with(&gtk::column(0).vexpand());
            if labelled && !tile.flag("hide_label", false) {
                content.with(&gtk::label(title).class("tile-label").cut_off().halign(Align::Start).margins(0, 10, 8))
            } else {
                content
            }
        } else {
            let icon = self.tile_icon(tile, size.icon).vexpand().valign(Align::Center);
            let content = gtk::column(if labelled { 4 } else { 0 }).vexpand().with(&icon);
            if labelled { content.with(&gtk::label(title).class("tile-label").cut_off()) } else { content }
        };
        let button = gtk::button_with(&content).class("square-tile").class(&format!("tile-size-{}", size.name));
        let button = button.class(&format!("tile-{key}")).no_focus_on_tap();
        if !labelled {
            button.set_tooltip(title);
        }
        let command = tile.text("cmd").to_string();
        self.on_click(&button, move |home| {
            if home.arrange.is_on() { home.ask_to_uninstall(key) } else { home.launch(&command) }
        });
        let right_click = gtk::first(gtk::right_click_gesture());
        right_click.on("pressed", self.handler(move |home, _| home.ask_to_uninstall(key)));
        button.add_controller(right_click);
        gtk::overlay(&button).size(length(size.columns), length(size.rows))
    }

    // ---- Arranging them

    fn show_buttons(&self) {
        let on = self.arrange.is_on();
        self.arrange.set_button_text(if on { "Done" } else { "Arrange" });
        self.organize.show(on);
        self.undo.show(on);
        self.undo.enable(!self.before.borrow().is_empty());
        self.usual_buttons.borrow().iter().for_each(|button| button.show(!on));
        if !self.showing_apps.get() {
            self.hint.set_text(if on { "Move a tile  •  Pull its corner to change the size  •  Tap it to uninstall the app" } else { home_hint() });
        }
    }

    fn arranging_changed(&self) {
        let on = self.arrange.is_on();
        if !on {
            self.put_down();
            self.before.borrow_mut().clear();
        }
        self.show_buttons();
        for shown in self.shown.borrow_mut().iter_mut() {
            if on && shown.marks.is_none() {
                self.mark(shown);
            }
            shown.marks.iter().flatten().for_each(|mark| mark.show(on));
        }
    }

    /// The cross and the corner of a tile
    fn mark(&self, shown: &mut Shown) {
        let key = shown.key;
        let cross = gtk::button("✕").class("tile-cross").class("ends").halign(Align::Start).valign(Align::Start).never_focused();
        self.on_click(&cross, move |home| home.remove_tile(key));
        let corner = gtk::label("⤡").class("tile-corner").halign(Align::End).valign(Align::End).pass_through();
        shown.widget.add_overlay(&cross);
        shown.widget.add_overlay(&corner);
        shown.marks = Some([cross, corner]);
    }

    fn index(&self, key: u32) -> Option<usize> {
        self.shown.borrow().iter().position(|shown| shown.key == key)
    }

    fn finger_on_grid(&self) -> (f64, f64) {
        let (x, y) = self.finger.get();
        (x, y + self.tiles_page.scrolled().0)
    }

    /// The gestures are on the grid and not on the tiles, so that they go on whatever happens to those.
    fn follow_fingers(&self) {
        let hold = gtk::first(gtk::long_press_gesture());
        let drag = gtk::first(gtk::drag_gesture());
        hold.delay(0.8);
        hold.on("pressed", self.handler(|home, values| {
            if home.held.get().is_none() && home.pick_up((values[1].double(), values[2].double())) {
                values[0].object().claim();
            }
        }));
        let start = Rc::new(Cell::new((0.0, 0.0)));
        let began = start.clone();
        drag.on("drag-begin", self.handler(move |home, values| {
            let at = (values[1].double(), values[2].double());
            began.set(at);
            home.used.set(false);
            home.finger_at(at);
            if home.arrange.is_on() && home.take_corner(at) {
                values[0].object().claim();
            }
        }));
        drag.on("drag-update", self.handler(move |home, values| {
            let (from, x, y) = (start.get(), values[1].double(), values[2].double());
            home.finger_at((from.0 + x, from.1 + y));
            // A finger that moves at once scrolls. A mouse does not, so it takes the tile along.
            let gesture = values[0].object();
            let mouse = home.held.get().is_none() && home.arrange.is_on() && x.hypot(y) > 8.0 && !gesture.is_finger();
            if mouse && home.pick_up(from) {
                gesture.claim();
            }
            home.drag_on(x.hypot(y));
        }));
        drag.on("drag-end", self.handler(|home, _| home.put_down()));
        drag.on("cancel", self.handler(|home, _| home.put_down()));
        drag.together_with(&hold);
        self.grid.add_controller(drag);
        self.grid.add_controller(hold);
    }

    fn finger_at(&self, (x, y): (f64, f64)) {
        self.finger.set((x, y - self.tiles_page.scrolled().0));
    }

    /// The tile at this place of the grid, and where its corners are
    fn tile_at(&self, (x, y): (f64, f64)) -> Option<(usize, (f64, f64), (f64, f64))> {
        let tiles = self.tiles.borrow();
        self.shown.borrow().iter().zip(tiles.iter()).enumerate().find_map(|(i, (shown, tile))| {
            let size = tiles::size(tile);
            let from = shown.goal;
            let to = (from.0 + f64::from(length(size.columns)), from.1 + f64::from(length(size.rows)));
            (x >= from.0 && y >= from.1 && x < to.0 && y < to.1).then_some((i, from, to))
        })
    }

    fn hold(&self, i: usize, hold: Hold) {
        self.before.borrow_mut().push(self.tiles.borrow().clone());
        let shown = self.shown.borrow();
        self.held.set(Some(Held { key: shown[i].key, hold, over: (i32::MIN, 0) }));
        self.used.set(true);
        self.grid.raise(&shown[i].widget);
        shown[i].widget.set_class("tile-held", true);
    }

    fn pick_up(&self, at: (f64, f64)) -> bool {
        let Some((i, from, _)) = self.tile_at(at) else { return false };
        self.arrange.turn(true);
        self.hold(i, Hold::Move(at.0 - from.0, at.1 - from.1));
        self.start_moving();
        true
    }

    fn take_corner(&self, at: (f64, f64)) -> bool {
        let Some((i, from, to)) = self.tile_at(at) else { return false };
        let corner = at.0 > to.0 - CORNER && at.1 > to.1 - CORNER;
        if corner {
            self.hold(i, Hold::Size { from, off: (to.0 - at.0, to.1 - at.1), pulled: false });
            self.start_moving();
        }
        corner
    }

    /// The finger has moved this far from where it began.
    fn drag_on(&self, far: f64) {
        let Some(mut held) = self.held.get() else { return };
        let Some(i) = self.index(held.key) else { return };
        let (x, y) = self.finger_on_grid();
        match held.hold {
            Hold::Move(left, above) => {
                let step = f64::from(UNIT + GAP);
                let cell = ((x - left) / step, (y - above) / step);
                let over = ((cell.0 * 2.0).round() as i32, (cell.1 * 2.0).round() as i32);
                if over != held.over {
                    held.over = over;
                    self.held.set(Some(held));
                    self.move_near(i, cell);
                }
            }
            Hold::Size { from, off, pulled } => {
                if !pulled && far < 10.0 {
                    return;
                }
                held.hold = Hold::Size { from, off, pulled: true };
                self.held.set(Some(held));
                self.resize(i, tiles::nearest_size(x + off.0 - from.0, y + off.1 - from.1), from);
            }
        }
    }

    /// Moves the tile in the order, so that it comes as close as it can to this column and row.
    fn move_near(&self, i: usize, cell: (f64, f64)) {
        let sizes: Vec<_> = self.tiles.borrow().iter().map(tiles::size).collect();
        let place = tiles::best_place(&sizes, i, self.columns(), cell);
        if place != i {
            let tile = self.tiles.borrow_mut().remove(i);
            self.tiles.borrow_mut().insert(place, tile);
            let shown = self.shown.borrow_mut().remove(i);
            self.shown.borrow_mut().insert(place, shown);
        }
        self.make_room();
    }

    /// Gives a tile another size. It stays as close to where it was as it can.
    fn resize(&self, i: usize, size: tiles::Size, from: (f64, f64)) {
        if tiles::size(&self.tiles.borrow()[i]) == size {
            return;
        }
        self.tiles.borrow_mut()[i].set("size", size.name.into());
        let mut old = self.shown.borrow_mut().remove(i);
        self.grid.remove(&old.widget);
        old.widget = self.tile(old.key, &self.tiles.borrow()[i], size);
        old.marks = None;
        self.mark(&mut old);
        old.widget.set_class("tile-held", self.held.get().is_some());
        self.grid.put(&old.widget, 0, 0);
        self.grid.place(&old.widget, old.at.0, old.at.1, 1.0, 1.0);
        self.shown.borrow_mut().insert(i, old);
        let step = f64::from(UNIT + GAP);
        self.move_near(i, (from.0 / step, from.1 / step));
    }

    /// The finger is gone.
    fn put_down(&self) {
        let Some(held) = self.held.take() else { return };
        if let Some(i) = self.index(held.key) {
            self.shown.borrow()[i].widget.set_class("tile-held", false);
            if let Hold::Size { from, pulled: false, .. } = held.hold {
                let next = tiles::next_size(&self.tiles.borrow()[i]); // only a tap on the corner
                self.resize(i, next, from);
            }
        }
        self.start_moving();
        self.changed();
    }

    /// Saves the tiles, if they are not as they were before.
    fn changed(&self) {
        if self.before.borrow().last() == Some(&*self.tiles.borrow()) {
            self.before.borrow_mut().pop();
        } else {
            self.save();
        }
        self.show_buttons();
    }

    fn save(&self) {
        if let Err(error) = tiles::save(&self.tiles.borrow()) {
            eprintln!("tiles.json: {error}");
        }
    }

    fn remove_tile(&self, key: u32) {
        if let Some(i) = self.index(key) {
            self.before.borrow_mut().push(self.tiles.borrow().clone());
            self.tiles.borrow_mut().remove(i);
            let shown = self.shown.borrow_mut().remove(i);
            self.grid.remove(&shown.widget);
            self.make_room();
            self.changed();
            self.show_pins();
        }
    }

    fn organize(&self) {
        self.before.borrow_mut().push(self.tiles.borrow().clone());
        let order = tiles::organized(&self.tiles.borrow(), &self.list.apps);
        let tiles = order.iter().map(|&i| self.tiles.borrow()[i].clone()).collect();
        let mut shown: Vec<_> = self.shown.take().into_iter().map(Some).collect();
        self.shown.replace(order.iter().filter_map(|&i| shown[i].take()).collect());
        self.tiles.replace(tiles);
        self.make_room();
        self.changed();
    }

    fn undo(&self) {
        let Some(before) = self.before.borrow_mut().pop() else { return };
        self.tiles.replace(before);
        self.show_tiles();
        self.save();
        self.show_buttons();
        self.show_pins();
    }

    fn tile_icon(&self, tile: &Json, size: i32) -> Object {
        let own = [tile.text("icon"), tile.text("icon_name")].into_iter().find(|icon| !icon.is_empty()).unwrap_or("");
        // Older tiles have a symbol in one color where their app has a real icon now.
        let old = ["sys-", "rail-"].iter().any(|kind| own.starts_with(&format!("/usr/share/ashlar/icons/{kind}")));
        let known = || self.list.icons.of_command(tile.text("id"), tile.text("title"), tile.text("cmd"));
        let name = if own.is_empty() || old { known() } else { own.to_string() };
        gtk::icon(&name, size).unwrap_or_else(|| {
            let glyph = Some(tile.text("glyph")).filter(|glyph| !glyph.is_empty()).unwrap_or("▪");
            gtk::label(glyph).class("tile-glyph")
        })
    }

    // ---- Uninstalling

    fn ask_to_uninstall(&self, key: u32) {
        if let Some(i) = self.index(key) {
            let tile = self.tiles.borrow()[i].clone();
            self.uninstaller.ask(tile.text("id"), title(&tile), tile.text("cmd"));
        }
    }

    /// Takes away what belongs to the app that is gone. Its tile is no longer in the file by now, or is hidden.
    fn app_uninstalled(&self) {
        self.work(|| (apps::installed_apps(), tiles::load(&apps::removed_apps())), |home, (now, kept)| {
            let now: HashSet<_> = now.into_iter().map(|app| app.id).collect();
            let apps = home.list.apps.iter().map(|app| app.id.clone());
            home.list.gone.replace(apps.filter(|id| !now.contains(id)).collect());
            home.filter_apps();

            let stays = |tile: &Json| kept.iter().any(|other| ["id", "cmd"].iter().all(|key| other.text(key) == tile.text(key)));
            let gone: Vec<_> = (0..home.tiles.borrow().len()).filter(|&i| !stays(&home.tiles.borrow()[i])).collect();
            for i in gone.into_iter().rev() {
                home.tiles.borrow_mut().remove(i);
                let shown = home.shown.borrow_mut().remove(i);
                home.grid.remove(&shown.widget);
            }
            // Undo must not bring it back.
            home.before.borrow_mut().iter_mut().for_each(|tiles| tiles.retain(stays));
            home.make_room();
            home.show_pins();
        });
    }

    // ---- All apps

    /// The rows of the second page, which are made when they are needed for the first time
    fn app_rows(&self) -> &[Row] {
        if self.list.rows.get().is_none() {
            let rows = (0..self.list.apps.len()).map(|app| self.app_row(app)).collect();
            let _ = self.list.rows.set(rows);
            self.show_pins();
            self.filter_apps();
        }
        self.list.rows.get().map_or(&[], Vec::as_slice)
    }

    fn app_icon(&self, app: &App) -> String {
        self.list.icons.of_app(app)
    }

    fn app_row(&self, i: usize) -> Row {
        let app = &self.list.apps[i];
        let icon = gtk::icon(&self.app_icon(app), 28).or_else(|| gtk::icon("application-x-executable", 28));
        let name = icon.iter().fold(gtk::row(12), |name, icon| name.with(icon));
        let open = gtk::button_with(&name.with(&gtk::label(&app.title).cut_off())).class("flat").hexpand();
        self.on_click(&open, move |home| home.launch(&home.list.apps[i].command));
        self.on_button_hold(&open, move |home| {
            let app = &home.list.apps[i];
            home.uninstaller.ask(&app.id, &app.title, &app.command);
        });
        let pin = gtk::button("").class("tile-btn");
        self.on_click(&pin, move |home| home.pin(i));
        let widget = gtk::row(12).class("app-row").with(&open).with(&pin);
        self.apps_box.clone().with(&widget);
        Row { app: i, widget, pin }
    }

    /// Start has put an app on Home or taken it off, and has written that already.
    pub fn read_tiles(&self) {
        let now = tiles::load(&apps::removed_apps());
        let same = |one: &Json, other: &Json| ["id", "cmd"].iter().all(|key| one.text(key) == other.text(key));
        let gone: Vec<_> = (0..self.tiles.borrow().len()).filter(|&i| !now.iter().any(|tile| same(tile, &self.tiles.borrow()[i]))).collect();
        for i in gone.into_iter().rev() {
            self.tiles.borrow_mut().remove(i);
            let shown = self.shown.borrow_mut().remove(i);
            self.grid.remove(&shown.widget);
        }
        for tile in now {
            if !self.tiles.borrow().iter().any(|old| same(old, &tile)) {
                let last = self.tiles.borrow().len();
                self.tiles.borrow_mut().push(tile);
                self.add_tile(last);
            }
        }
        self.color_tiles();
        self.make_room();
        self.show_pins();
    }

    fn show_pins(&self) {
        let tiles = self.tiles.borrow();
        for row in self.list.rows.get().into_iter().flatten() {
            let pinned = tiles.iter().any(|tile| tile.text("id") == self.list.apps[row.app].id);
            row.pin.set_button_text(if pinned { "Unpin" } else { "Pin to Home" });
        }
    }

    fn filter_apps(&self) {
        let wanted = self.search.typed().trim().to_lowercase();
        for row in self.list.rows.get().into_iter().flatten() {
            let app = &self.list.apps[row.app];
            row.widget.show(app.matches(&wanted) && !self.list.gone.borrow().contains(&app.id));
        }
    }

    /// Puts an app on Home, or takes it off.
    fn pin(&self, i: usize) {
        let app = &self.list.apps[i];
        let pinned = self.tiles.borrow().iter().position(|tile| tile.text("id") == app.id);
        if let Some(pinned) = pinned {
            self.tiles.borrow_mut().remove(pinned);
            let shown = self.shown.borrow_mut().remove(pinned);
            self.grid.remove(&shown.widget);
        } else {
            let last = self.tiles.borrow().len();
            self.tiles.borrow_mut().push(tiles::tile_of(app, &self.app_icon(app)));
            self.add_tile(last);
        }
        self.color_tiles();
        self.make_room();
        self.save();
        self.show_pins();
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if let Some((screen, handler)) = &self.screen {
            screen.off(handler.get());
        }
        self.window.destroy();
        // The pictures on tiles belong to this.
        STYLES.with(|(_, style)| style.load(""));
    }
}

/// Where a column or row begins
fn position(unit: usize) -> f64 {
    f64::from(unit as i32 * (UNIT + GAP))
}

fn title(tile: &Json) -> &str {
    Some(tile.text("title")).filter(|title| !title.is_empty()).unwrap_or("App")
}

/// The picture that fills the tile, if it has one
fn cover(tile: &Json) -> Option<&str> {
    let path = tile.text("cover");
    (!path.is_empty() && !path.contains(['"', '\\', '\n']) && Path::new(path).exists()).then_some(path)
}

fn tile_css(key: u32, tile: &Json, solid: f64) -> String {
    let color = Some(tile.text("color")).filter(|color| !color.is_empty() && !color.contains(['{', '}', ';']));
    // Also the tiles somebody has from before get calm colors.
    let color = color.unwrap_or("#4d7ca8");
    let color = if color.len() == 7 && color.starts_with('#') { theme::quiet(color) } else { color.into() };
    let picture = match cover(tile) {
        Some(path) => format!(
            "background-image: {}, url(\"file://{path}\"); {}; padding: 0px;", theme::lights(), theme::LIT
        ),
        None => String::new(),
    };
    format!(".tile-{key} {{ background-color: alpha({color}, {solid}); {picture} }}")
}

fn settings() -> Json {
    fs::read_to_string(home(".config/ashlar/settings.json")).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null)
}

/// Reads the background again, which Settings can change while Home is open.
pub fn load_style() {
    let settings = settings();
    let color = Some(settings.text("start_bg")).filter(|color| !color.is_empty() && !color.contains(['{', '}', ';']));
    let color = color.unwrap_or("#001f33").to_string();
    let picture = home(".config/ashlar/wallpaper-soft.png");
    let changed = fs::metadata(&picture).and_then(|file| file.modified()).ok();
    let veil = theme::solid(theme::frost(&settings), 0.04, 0.88);
    let now = format!("{color} {veil} {changed:?}");
    if BACKGROUND.replace(now.clone()) != now {
        let picture = if changed.is_some() { format!("url(\"file://{}\")", picture.display()) } else { format!("linear-gradient({color}, {color})") };
        let css = include_str!("home.css").replace("%BACKGROUND%", &color);
        let css = css.replace("%VEIL%", &veil.to_string()).replace("%PICTURE%", &picture);
        STYLES.with(|(style, _)| style.load(&css));
    }
}
