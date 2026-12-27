//! Home: flat square tiles, and all apps on a second page below them.
//!
//!   - Swipe up, or tap the arrow, for all apps from A to Z, where apps can be pinned to Home.
//!   - Hold a tile, or tap Arrange, to move, resize or remove tiles.
//!   - The tiles are in tiles.json, which the App Store writes too.

use crate::gtk::{self, Align, Layer, Object, Style};
use ashlar_native::apps::{self, App, Icons};
use ashlar_native::json::Json;
use ashlar_native::network::{Network, network};
use ashlar_native::tiles::{self, GAP, UNIT, length};
use ashlar_native::{home, spawn_shell};
use std::cell::{Cell, OnceCell, RefCell};
use std::fs;
use std::path::Path;
use std::rc::{Rc, Weak};

const PIN_COLORS: [&str; 8] =
    ["#0078d7", "#008299", "#00a300", "#b91d47", "#da532c", "#603cba", "#2d89ef", "#5133ab"];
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

/// A tile on its way to its place
struct Gliding {
    tile: Object,
    column: usize,
    x: f64,
    y: f64,
}

struct AppList {
    apps: Vec<App>,
    icons: Icons,
    rows: OnceCell<Vec<Row>>,
}

pub struct Home {
    /// For the functions that GTK keeps, which must not keep Home itself
    me: Weak<Home>,
    window: Object,
    content: Object,
    heading: Object,
    arrange: Object,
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
    /// What is in the grid now
    shown: RefCell<Vec<Object>>,
    /// Counts how often that was replaced
    round: Cell<u32>,
    list: AppList,
    showing_apps: Cell<bool>,
    leaving: Cell<bool>,
    on_closed: Box<dyn Fn()>,
}

thread_local! {
    /// The sheet of Home, and that with the colors and pictures of the tiles
    static STYLES: (Style, Style) = (Style::new(600), Style::new(801));
    /// The color that the sheet of Home has been loaded with
    static BACKGROUND: RefCell<String> = RefCell::default();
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
            window: gtk::screen_window("Ashlar Home", "ashlar-home", Layer::Top).class("ashlar-home-bg"),
            content: gtk::column(18).class("ashlar-stage").margins(38, 44, 24),
            heading: gtk::label("").class("ashlar-title").left().hexpand(),
            arrange: gtk::toggle_button("Arrange").class("tile-btn"),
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
            round: Cell::new(0),
            list: AppList { apps, icons, rows: OnceCell::new() },
            showing_apps: Cell::new(search),
            leaving: Cell::new(false),
            on_closed: Box::new(on_closed),
        });
        home.build();
        home.listen();
        home.show_tiles();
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

    /// A function for GTK that does nothing any more once Home is gone
    fn handler(&self, call: impl Fn(&Home, &[gtk::Value]) + 'static) -> impl Fn(&[gtk::Value]) -> bool + 'static {
        let me = self.me.clone();
        move |values| {
            if let Some(home) = me.upgrade() {
                call(&home, values);
            }
            true
        }
    }

    fn later(&self, ms: u32, call: impl Fn(&Home) + 'static) {
        let me = self.me.clone();
        gtk::once_after(ms, move || {
            if let Some(home) = me.upgrade() {
                call(&home);
            }
        });
    }

    fn on_click(&self, button: &Object, call: impl Fn(&Home) + 'static) {
        button.on("clicked", self.handler(move |home, _| call(home)));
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
        let user = symbol("sys-user.svg", 16).iter().fold(user, |user, icon| user.with(icon));
        let user = gtk::button_with(&user.with(&gtk::label("ashlar"))).class("tile-btn");
        let user = user.tooltip("Lock Screen (Surface Go 2 IR Face Unlock)");
        self.on_click(&user, |home| home.launch("/usr/local/bin/ashlar-lock"));
        let power = small("sys-power.svg", "⏻");
        self.on_click(&power, |home| home.launch("/usr/local/bin/ashlar-rail controls"));

        let header = symbol("ashlar-logo.svg", 34).iter().fold(gtk::row(12), |header, logo| header.with(logo));
        let header = header.with(&self.heading).with(&wifi).with(&self.arrange).with(&find).with(&user).with(&power);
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
        self.window.set_child(&content.with(&self.pages).with(&footer));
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
            if let Some(home) = me.upgrade().filter(|_| escape) {
                home.leave();
            }
            escape
        });
        self.window.add_controller(keys);
        self.arrange.on("toggled", self.handler(|home, _| home.show_tiles()));
        self.search.on("search-changed", self.handler(|home, _| home.filter_apps()));
        self.on_click(&self.arrow, |home| home.go_to(!home.showing_apps.get()));
        self.pages.on("page-changed", self.handler(|home, values| home.page_changed(values[1].uint() == 1)));
        self.turn_at_the_end(&self.tiles_page, true);
        self.turn_at_the_end(&self.apps_page, false);
        if let Some((screen, handler)) = &self.screen {
            handler.set(screen.on("notify::geometry", self.handler(|home, _| home.show_tiles())));
        }
        let me = self.me.clone();
        gtk::every(5000, move || {
            let Some(home) = me.upgrade() else { return false };
            home.refresh_network();
            true
        });
    }

    /// Scrolling on at the end of the tiles goes to the apps, and at the top of the apps to the tiles.
    fn turn_at_the_end(&self, scroller: &Object, to_apps: bool) {
        let edge = if to_apps { BOTTOM } else { TOP };
        scroller.on("edge-overshot", self.handler(move |home, values| {
            if values[1].enumeration() == edge && home.showing_apps.get() != to_apps {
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
            began_at_edge.set(end && home.showing_apps.get() != to_apps);
        }));
        swipe.on("drag-end", self.handler(move |home, values| {
            let (x, y) = (values[1].double(), values[2].double());
            let far = y.abs() > 55.0 && y.abs() > x.abs() * 1.15;
            if at_edge.get() && far && (y < 0.0) == to_apps {
                home.go_to(to_apps);
            }
        }));
        scroller.add_controller(swipe);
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
            "Swipe down (or tap ↓): Back to Home  •  Type to search apps"
        } else {
            "Swipe up (or tap ↑): All apps  •  From the right edge: Menu  •  From the left edge: Open windows"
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
        let me = self.me.clone();
        gtk::in_background(network, move |network| {
            let Some(home) = me.upgrade() else { return };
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

    fn show_tiles(&self) {
        let tiles = self.tiles.borrow();
        let arranging = self.arrange.is_on();
        let sizes: Vec<_> = tiles.iter().map(tiles::size).collect();
        let columns = tiles::columns(self.screen.as_ref().map_or(1280, |(screen, _)| gtk::width(screen)));
        let (places, rows) = tiles::arrange(&sizes, columns);

        let colors: Vec<_> = tiles.iter().enumerate().map(|(i, tile)| tile_css(i, tile)).collect();
        STYLES.with(|(_, style)| style.load(&colors.join("\n")));

        let mut gliding = Vec::new();
        for old in self.shown.take() {
            self.grid.remove(&old);
        }
        for (i, (tile, (column, row))) in tiles.iter().zip(places).enumerate() {
            let size = sizes[i];
            let widget = if arranging { self.arranged_tile(i, tile, size) } else { self.tile(tile, size) };
            let widget = widget.class(&format!("tile-{i}")).size(length(size.columns), length(size.rows));
            let (x, y) = (column as i32 * (UNIT + GAP), row as i32 * (UNIT + GAP));
            self.grid.put(&widget, x, y);
            if !arranging {
                widget.set_opacity(0.0);
                gliding.push(Gliding { tile: widget.clone(), column, x: x.into(), y: y.into() });
            }
            self.shown.borrow_mut().push(widget);
        }
        self.grid.clone().size(length(columns), length(rows));
        self.glide_in(gliding);
    }

    /// Moves the tiles to their places. They must not change their size on the way: GTK then draws all text
    /// in many sizes, which takes more memory every time.
    fn glide_in(&self, tiles: Vec<Gliding>) {
        let round = self.round.get().wrapping_add(1);
        self.round.set(round);
        let me = self.me.clone();
        let mut began = None;
        self.grid.on_frame(move || {
            let Some(home) = me.upgrade().filter(|home| home.round.get() == round) else { return false };
            let ms = gtk::frame_ms() - *began.get_or_insert_with(gtk::frame_ms);
            for Gliding { tile, column, x, y } in &tiles {
                let done = tiles::glide(ms, *column);
                home.grid.place(tile, x + 48.0 * (1.0 - done), *y, 1.0, 1.0);
                tile.set_opacity(done);
            }
            !tiles::glided(ms)
        });
    }

    fn tile(&self, tile: &Json, size: tiles::Size) -> Object {
        let title = title(tile);
        let labelled = size.name != "small";
        let content = if cover(tile).is_some() {
            let content = gtk::column(0).vexpand().hexpand().with(&gtk::column(0).vexpand());
            if labelled && !tile.flag("hide_label", false) {
                content.with(&gtk::label(title).class("tile-label").halign(Align::Start).margins(0, 10, 8))
            } else {
                content
            }
        } else {
            let icon = self.tile_icon(tile, size.icon).vexpand().valign(Align::Center);
            let content = gtk::column(if labelled { 4 } else { 0 }).vexpand().with(&icon);
            if labelled { content.with(&gtk::label(title).class("tile-label").cut_off()) } else { content }
        };
        let button = gtk::button_with(&content).class("square-tile").class(&format!("tile-size-{}", size.name));
        if !labelled {
            button.set_tooltip(title);
        }
        let command = tile.text("cmd").to_string();
        self.on_click(&button, move |home| home.launch(&command));
        let hold = gtk::long_press_gesture();
        hold.on("pressed", self.handler(|home, _| home.arrange.turn(true)));
        button.add_controller(hold);
        button
    }

    /// Not a button: that would take the taps that are meant for the buttons in it.
    fn arranged_tile(&self, i: usize, tile: &Json, size: tiles::Size) -> Object {
        let below = if cover(tile).is_some() { gtk::column(0) } else { self.tile_icon(tile, size.icon) };
        let button = |text: &str, help: &str| {
            let button = gtk::button(text).class("tile-edit-btn").hexpand().vexpand();
            button.tooltip(&format!("{}: {help}", title(tile)))
        };
        let earlier = button("◀", "Move earlier");
        self.on_click(&earlier, move |home| home.change_tiles(|tiles| i > 0 && swap(tiles, i - 1)));
        let later = button("▶", "Move later");
        self.on_click(&later, move |home| home.change_tiles(|tiles| swap(tiles, i)));
        let letter = size.name[..1].to_uppercase();
        let resize = button(&format!("⤢{letter}"), "Resize (Small / Medium / Wide / Tall / Large)");
        self.on_click(&resize, move |home| home.change_tiles(|tiles| {
            let Some(tile) = tiles.get_mut(i) else { return false };
            tile.set("size", tiles::next_size(tile).name.into());
            true
        }));
        let unpin = button("✕", "Unpin tile");
        self.on_click(&unpin, move |home| {
            home.change_tiles(|tiles| i < tiles.len() && { tiles.remove(i); true });
            home.show_pins();
        });
        let whole = gtk::overlay(&below.hexpand().vexpand()).class("edit-tile");
        let above = gtk::row(0).even().with(&earlier).with(&later);
        let below = gtk::row(0).even().with(&resize).with(&unpin);
        whole.add_overlay(&gtk::column(0).even().with(&above).with(&below));
        whole
    }

    /// Changes the tiles, saves them and shows them, unless the function returns false.
    fn change_tiles(&self, change: impl FnOnce(&mut Vec<Json>) -> bool) {
        if change(&mut self.tiles.borrow_mut()) {
            if let Err(error) = tiles::save(&self.tiles.borrow()) {
                eprintln!("tiles.json: {error}");
            }
            self.show_tiles();
        }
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
        if app.icon.is_empty() { self.list.icons.of_command(&app.id, &app.title, &app.command) } else { app.icon.clone() }
    }

    fn app_row(&self, i: usize) -> Row {
        let app = &self.list.apps[i];
        let icon = gtk::icon(&self.app_icon(app), 28).or_else(|| gtk::icon("application-x-executable", 28));
        let name = icon.iter().fold(gtk::row(12), |name, icon| name.with(icon));
        let open = gtk::button_with(&name.with(&gtk::label(&app.title).cut_off())).class("flat").hexpand();
        self.on_click(&open, move |home| home.launch(&home.list.apps[i].command));
        let pin = gtk::button("").class("tile-btn");
        self.on_click(&pin, move |home| home.pin(i));
        let widget = gtk::row(12).class("app-row").with(&open).with(&pin);
        self.apps_box.clone().with(&widget);
        Row { app: i, widget, pin }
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
            row.widget.show(app.title.to_lowercase().contains(&wanted) || app.id.contains(&wanted));
        }
    }

    /// Puts an app on Home, or takes it off.
    fn pin(&self, i: usize) {
        let app = &self.list.apps[i];
        self.change_tiles(|tiles| {
            if let Some(pinned) = tiles.iter().position(|tile| tile.text("id") == app.id) {
                tiles.remove(pinned);
                return true;
            }
            let icon = self.app_icon(app);
            let kind = if icon.starts_with('/') { "icon" } else { "icon_name" };
            tiles.push(ashlar_native::json::object([
                ("id", app.id.as_str().into()),
                ("title", app.title.chars().take(16).collect::<String>().as_str().into()),
                ("glyph", app.title.chars().take(1).collect::<String>().to_uppercase().as_str().into()),
                ("color", PIN_COLORS[i % PIN_COLORS.len()].into()),
                ("cmd", app.command.as_str().into()),
                (kind, icon.as_str().into()),
            ]));
            true
        });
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

fn swap(tiles: &mut [Json], i: usize) -> bool {
    let there = i + 1 < tiles.len();
    if there {
        tiles.swap(i, i + 1);
    }
    there
}

fn title(tile: &Json) -> &str {
    Some(tile.text("title")).filter(|title| !title.is_empty()).unwrap_or("App")
}

/// The picture that fills the tile, if it has one
fn cover(tile: &Json) -> Option<&str> {
    let path = tile.text("cover");
    (!path.is_empty() && !path.contains(['"', '\\', '\n']) && Path::new(path).exists()).then_some(path)
}

fn tile_css(i: usize, tile: &Json) -> String {
    let color = Some(tile.text("color")).filter(|color| !color.is_empty() && !color.contains(['{', '}', ';']));
    let color = color.unwrap_or("#0078d7");
    let picture = match cover(tile) {
        Some(path) => format!(
            "background-image: url(\"file://{path}\"); background-size: cover; background-position: center; \
             background-repeat: no-repeat; padding: 0px;"
        ),
        None => "background-image: none;".into(),
    };
    format!(".tile-{i} {{ background-color: {color}; {picture} }}")
}

/// Reads the background again, which Settings can change while Home is open.
pub fn load_style() {
    let settings = fs::read_to_string(home(".config/ashlar/settings.json")).ok().and_then(|text| Json::parse(&text));
    let settings = settings.unwrap_or(Json::Null);
    let color = Some(settings.text("start_bg")).filter(|color| !color.is_empty() && !color.contains(['{', '}', ';']));
    let color = color.unwrap_or("#001f33").to_string();
    if BACKGROUND.replace(color.clone()) != color {
        let css = include_str!("home.css").replace("%BACKGROUND%", &color);
        STYLES.with(|(style, _)| style.load(&css));
    }
}
