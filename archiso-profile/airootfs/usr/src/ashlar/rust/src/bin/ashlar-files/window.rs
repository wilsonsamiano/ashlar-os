//! The window of Ashlar Files: tabs, navigation, breadcrumbs + address bar, Quick Access, Favorites,
//! Color Tags, Drives, touch & mouse selection, drag-and-drop, Quick Look and Inspector.

use crate::gtk::app::{self as gtk_app, Cells, Spot, Use};
use crate::gtk::{self, Align, Object, Screen};
use crate::inspector::Inspector;
use crate::pictures::{Reader, Small};
use crate::{ID, app};
use ashlar_native::files::{self, ArchiveKind, Clash, Entry, Filter, Outcome, Sort, TagColor, Undo, Work};
use ashlar_native::json::{Json, object};
use ashlar_native::{home, quote_word, store_details};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

const SORTS: [(Sort, &str); 4] = [
    (Sort::Name, "Name"),
    (Sort::Newest, "Date modified"),
    (Sort::Largest, "Size"),
    (Sort::Kind, "Type"),
];
const MOST_FOUND: usize = 500;
const MOST_RECENT: usize = 150;
const MOST_PICTURES: usize = 240;

#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Place {
    Folder(PathBuf),
    Recent,
    Tagged(TagColor),
    Trash,
    /// Search below a folder with optional words and kind filter
    Found(PathBuf, String, Filter),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ViewMode {
    List,
    CompactGrid,
    Grid,
    LargeGrid,
}

impl ViewMode {
    fn from_name(name: &str) -> ViewMode {
        match name {
            "list" => ViewMode::List,
            "compact" => ViewMode::CompactGrid,
            "large" => ViewMode::LargeGrid,
            _ => ViewMode::Grid,
        }
    }

    fn name(self) -> &'static str {
        match self {
            ViewMode::List => "list",
            ViewMode::CompactGrid => "compact",
            ViewMode::Grid => "grid",
            ViewMode::LargeGrid => "large",
        }
    }

    fn step(self, delta: i32) -> ViewMode {
        const ORDER: [ViewMode; 4] = [ViewMode::List, ViewMode::CompactGrid, ViewMode::Grid, ViewMode::LargeGrid];
        let idx = ORDER.iter().position(|mode| *mode == self).unwrap_or(2) as i32;
        ORDER[(idx + delta).clamp(0, 3) as usize]
    }
}

pub(crate) struct Tab {
    pub place: Place,
    pub before: Vec<Place>,
    pub after: Vec<Place>,
}

impl Tab {
    fn new(place: Place) -> Tab {
        Tab { place, before: Vec::new(), after: Vec::new() }
    }
}

/// Widgets inside one recycled GridView cell
struct Look {
    whole: Object,
    image: Object,
    name: Object,
    tag_badge: Object,
    sel_badge: Object,
    more: Object,
    col_kind: Option<Object>,
    col_date: Option<Object>,
    col_size: Option<Object>,
    path: PathBuf,
    at: Option<usize>,
}

pub(crate) struct Window {
    pub me: Weak<Window>,
    pub window: Object,
    title: Object,
    split: Object,
    side: Object,
    pub menu_host: Object,
    pub popover: Object,

    back_btn: Object,
    forward_btn: Object,
    up_btn: Object,
    new_tab_head: Object,
    pub info_toggle: Object,
    search_toggle: Object,

    tabs_bar: Object,
    tabs_row: Object,
    path_bar: Object,
    address_editing: Cell<bool>,

    tools: Object,
    trash_tools: Object,
    options: Object,
    list_header: Object,
    col_name_btn: Object,
    col_date_btn: Object,
    col_kind_btn: Object,
    col_size_btn: Object,

    search_bar: Object,
    search: Object,
    search_everywhere: Cell<bool>,
    search_scope_btn: Object,
    search_filter: Cell<Filter>,
    filter_buttons: RefCell<Vec<(Filter, Object)>>,

    ask: Object,
    asked: RefCell<Option<Object>>,

    pub main_stack: Object,
    pub browse_page: Object,
    pub browser_box: Object,
    pub inspector: Inspector,

    back_layer: Object,
    back_arrow: Object,
    back_start_y: Cell<f64>,
    back_active: Cell<bool>,

    cells: Cells,
    empty: Object,
    about: Object,
    pub toasts: Object,
    work_bar: Object,
    work_text: Object,
    meter: Object,

    new_btn: Object,
    select_btn: Object,
    trash_select_btn: Object,
    copy: Object,
    cut: Object,
    paste: Object,
    preview_btn: Object,
    more_btn: Object,
    trash: Object,
    restore: Object,
    delete: Object,
    empty_trash: Object,

    sort_dropdown: RefCell<Option<Object>>,
    order_btn: Object,
    view_buttons: RefCell<Vec<(ViewMode, Object)>>,
    hidden_btn: Object,

    tabs: RefCell<Vec<Tab>>,
    current_tab: Cell<usize>,

    entries: RefCell<Vec<Entry>>,
    looks: RefCell<HashMap<usize, Look>>,
    pictures: RefCell<HashMap<PathBuf, (Option<SystemTime>, Object)>>,
    reader: Reader,
    pale: RefCell<HashSet<PathBuf>>,
    dragging: RefCell<HashSet<PathBuf>>,
    is_dragging: Cell<bool>,
    watched: RefCell<Option<Object>>,
    listing: Cell<u32>,
    listing_soon: Cell<bool>,
    stop_search: RefCell<Arc<AtomicBool>>,
    find: RefCell<Vec<PathBuf>>,
    clipboard: Object,
    working: RefCell<Option<Arc<Work>>>,
    undo: RefCell<Vec<Undo>>,
    drives: RefCell<String>,

    favorites: RefCell<Vec<PathBuf>>,
    tags: RefCell<HashMap<PathBuf, TagColor>>,

    view_mode: Cell<ViewMode>,
    hidden: Cell<bool>,
    sort: Cell<Sort>,
    reversed: Cell<bool>,
    select_mode: Cell<bool>,
    cell_menu_claimed: Cell<bool>,
    pinch_base: Cell<Option<ViewMode>>,
}

impl Screen for Window {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

fn settings_file() -> PathBuf {
    home(".local/share/ashlar-files.json")
}

fn tags_file() -> PathBuf {
    home(".local/share/ashlar-files-tags.json")
}

fn many(count: usize) -> String {
    format!("{count} {}", if count == 1 { "item" } else { "items" })
}

fn place_title(place: &Place) -> String {
    match place {
        Place::Folder(folder) if *folder == home("") => "Home".into(),
        Place::Folder(folder) if folder == Path::new("/") => "This Device".into(),
        Place::Folder(folder) => files::name_of(folder),
        Place::Recent => "Recent".into(),
        Place::Tagged(color) => format!("{} Tag", color.name()),
        Place::Trash => "Trash".into(),
        Place::Found(_, words, _) if !words.is_empty() => format!("Search: {words}"),
        Place::Found(_, _, filter) => {
            let name = Filter::ALL.iter().find(|(f, _)| *f == *filter).map_or("Filtered", |(_, label)| *label);
            format!("Filter: {name}")
        }
    }
}

fn place_icon(place: &Place) -> &'static str {
    match place {
        Place::Folder(folder) if *folder == home("") => "user-home",
        Place::Folder(folder) if folder == Path::new("/") => "drive-harddisk",
        Place::Folder(_) => "folder",
        Place::Recent => "document-open-recent-symbolic",
        Place::Tagged(_) => "starred-symbolic",
        Place::Trash => "user-trash",
        Place::Found(..) => "system-search-symbolic",
    }
}

impl Window {
    fn new() -> Rc<Window> {
        let saved = std::fs::read_to_string(settings_file()).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null);
        let saved_tags = std::fs::read_to_string(tags_file()).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null);
        let favorites = files::favorites_from(&saved);
        let tags = files::parse_tags(&saved_tags);

        let btn = |text: &str, about: &str| gtk::button(text).hexpand().never_focused().tooltip(about);
        let title = gtk::label("Files").class("title").cut_off();
        let toasts_inner = gtk::column(0);
        let menu_host = gtk::column(0).class("files").vexpand().hexpand();
        let popover = gtk_app::menu_popover(&menu_host);

        let arrow_size = store_details::BACK_ARROW_SIZE as i32;
        let back_layer = gtk::fixed().hexpand().vexpand().clipped().pass_through();
        let back_arrow = gtk::label("←").class("back-edge-arrow").size(arrow_size, arrow_size).centered().pass_through();
        back_layer.put(&back_arrow, 0, 0);
        back_arrow.set_shown(false);

        let view_mode = ViewMode::from_name(saved.text("view"));
        let reversed = saved.get("reversed") == Some(&Json::Bool(true));
        let hidden = saved.get("hidden") == Some(&Json::Bool(true));
        let sort = SORTS.iter().find(|(_, name)| *name == saved.text("sort")).map_or(Sort::Name, |(sort, _)| *sort);

        Rc::new_cyclic(|me: &Weak<Window>| {
            let shown = me.clone();
            Window {
                me: me.clone(),
                window: gtk_app::window("Files", 980, 660).size(360, 320),
                split: gtk_app::split_view(&gtk::label(""), &gtk::label(""), (192.0, 224.0)).vexpand(),
                title,
                side: gtk::column(2).class("files-side"),
                menu_host,
                popover,

                back_btn: gtk::icon_button("go-previous-symbolic").tooltip("Back (Alt+Left)").never_focused(),
                forward_btn: gtk::icon_button("go-next-symbolic").tooltip("Forward (Alt+Right)").never_focused(),
                up_btn: gtk::icon_button("go-up-symbolic").tooltip("Enclosing folder (Alt+Up)").never_focused(),
                new_tab_head: gtk::icon_button("tab-new-symbolic").tooltip("New tab (Ctrl+T)").never_focused(),
                info_toggle: gtk_app::toggle_button_with(&gtk::icon_or("dialog-information-symbolic", 16, "i"))
                    .tooltip("Details & Properties (Ctrl+I)")
                    .never_focused(),
                search_toggle: gtk_app::toggle_button_with(&gtk::icon_or("system-search-symbolic", 16, "🔍"))
                    .tooltip("Search & Filter (Ctrl+F)")
                    .never_focused(),

                tabs_bar: gtk::row(4).class("files-tabs"),
                tabs_row: gtk::row(4),
                path_bar: gtk::column(0).class("files-path"),
                address_editing: Cell::new(false),

                tools: gtk_app::wrapping_row(6).class("files-bar"),
                trash_tools: gtk_app::wrapping_row(6).class("files-bar"),
                options: gtk_app::wrapping_row(6).class("files-bar"),
                list_header: gtk::row(10).class("files-cols"),
                col_name_btn: gtk::button("Name").class("flat").hexpand().never_focused(),
                col_date_btn: gtk::button("Modified").class("flat").size(136, -1).never_focused(),
                col_kind_btn: gtk::button("Type").class("flat").size(140, -1).never_focused(),
                col_size_btn: gtk::button("Size").class("flat").size(86, -1).never_focused(),

                search_bar: gtk::column(2),
                search: gtk::search_field("Search files and folders…").hexpand(),
                search_everywhere: Cell::new(false),
                search_scope_btn: gtk::toggle_button("Everywhere").never_focused().tooltip("Search across all of Home"),
                search_filter: Cell::new(Filter::All),
                filter_buttons: RefCell::default(),

                ask: gtk::column(0),
                asked: RefCell::default(),

                main_stack: gtk::stack(0).vexpand().hexpand(),
                browse_page: gtk::column(0).vexpand().hexpand(),
                browser_box: gtk::row(0).vexpand().hexpand(),
                inspector: Inspector::new(),

                back_layer,
                back_arrow,
                back_start_y: Cell::new(0.0),
                back_active: Cell::new(false),

                cells: Cells::new(),
                empty: gtk::label("").class("files-empty").wrapped().lines_centered().centered().pass_through(),
                about: gtk::label("").class("files-about").cut_off(),
                toasts: gtk_app::toasts(&toasts_inner),
                work_bar: gtk::row(10).class("files-work"),
                work_text: gtk::label("").cut_off().hexpand().says(),
                meter: gtk::progress_bar().hexpand().valign(Align::Center),

                new_btn: btn("+ New", "New folder or file (Ctrl+Shift+N)"),
                select_btn: gtk::toggle_button("Select").hexpand().never_focused().tooltip("Touch multi-select mode"),
                trash_select_btn: gtk::toggle_button("Select").hexpand().never_focused().tooltip("Touch multi-select mode"),
                copy: btn("Copy", "Ctrl+C"),
                cut: btn("Cut", "Ctrl+X"),
                paste: btn("Paste", "Ctrl+V"),
                preview_btn: btn("Preview", "Quick Look (Spacebar)"),
                more_btn: btn("More ⋯", "Rename, Compress, Extract, Tags, Duplicate, Info…"),
                trash: btn("Trash", "Move to Trash (Delete)").class("ends"),
                restore: btn("Restore", "Put back where it came from"),
                delete: btn("Delete forever", "Permanently delete (Delete)").class("ends"),
                empty_trash: btn("Empty trash", "Permanently delete everything in Trash").class("ends"),

                sort_dropdown: RefCell::default(),
                order_btn: gtk::button(if reversed { "↓ Reverse" } else { "↑ Normal" })
                    .hexpand()
                    .never_focused()
                    .tooltip("Reverse sort order"),
                view_buttons: RefCell::default(),
                hidden_btn: gtk::toggle_button("Hidden").hexpand().never_focused().tooltip("Show dotfiles (Ctrl+H)"),

                tabs: RefCell::new(vec![Tab::new(Place::Folder(home("")))]),
                current_tab: Cell::new(0),

                entries: RefCell::default(),
                looks: RefCell::default(),
                pictures: RefCell::default(),
                reader: Reader::new(move |small| {
                    if let Some(window) = shown.upgrade() {
                        window.show_picture(&small);
                    }
                }),
                pale: RefCell::default(),
                dragging: RefCell::default(),
                is_dragging: Cell::new(false),
                watched: RefCell::default(),
                listing: Cell::new(0),
                listing_soon: Cell::new(false),
                stop_search: RefCell::default(),
                find: RefCell::default(),
                clipboard: gtk_app::clipboard(),
                working: RefCell::default(),
                undo: RefCell::default(),
                drives: RefCell::default(),

                favorites: RefCell::new(favorites),
                tags: RefCell::new(tags),

                view_mode: Cell::new(view_mode),
                hidden: Cell::new(hidden),
                sort: Cell::new(sort),
                reversed: Cell::new(reversed),
                select_mode: Cell::new(false),
                cell_menu_claimed: Cell::new(false),
                pinch_base: Cell::new(None),
            }
        })
    }

    fn build(&self) {
        let sections = gtk::toggle_button("").tooltip("Toggle sidebar").never_focused();
        sections.set_button_icon("sidebar-show-symbolic");

        self.on_click(&self.back_btn, Window::go_back);
        self.on_click(&self.forward_btn, Window::go_forward);
        self.on_click(&self.up_btn, Window::go_up);
        self.on_click(&self.new_tab_head, |window| window.new_tab(window.place(), true));

        let view_head = gtk::icon_button("view-grid-symbolic").tooltip("View, sort & zoom options").never_focused();
        self.on_click(&view_head, |window| window.options.show(!window.options.is_visible()));

        self.info_toggle.on(
            "toggled",
            self.handler(|window, values| {
                let on = values[0].object().is_on();
                if on != window.inspector.pane.is_visible() {
                    window.show_inspector(on);
                }
            }),
        );
        self.search_toggle.on(
            "toggled",
            self.handler(|window, values| {
                let on = values[0].object().is_on();
                if on != window.search_bar.is_visible() {
                    window.show_search(on);
                }
            }),
        );

        // Keep the translucent glass headerbar ultra-compact (< 305px min width) so 360pt & 426pt split windows never overflow!
        let bar = gtk_app::header_bar(&self.title);
        bar.at_start(&sections);
        bar.at_start(&self.back_btn);
        bar.at_end(&self.search_toggle);
        bar.at_end(&self.info_toggle);
        bar.at_end(&view_head);

        // Multi-tab strip (auto-shown when 2+ tabs are open)
        let add_tab_btn = gtk::button("+").class("tab-add").tooltip("New tab (Ctrl+T)").never_focused();
        self.on_click(&add_tab_btn, |window| window.new_tab(window.place(), true));
        let tabs_scroller = gtk::row_scroller(&self.tabs_row).hexpand();
        let _ = self.tabs_bar.clone().with(&tabs_scroller).with(&add_tab_btn);
        self.tabs_bar.show(false);

        // Primary action toolbar
        let new_anchor = self.new_btn.clone();
        self.on_click(&self.new_btn, move |window| window.open_new_menu(&new_anchor));
        self.select_btn.on(
            "toggled",
            self.handler(|window, values| window.set_select_mode(values[0].object().is_on())),
        );
        self.trash_select_btn.on(
            "toggled",
            self.handler(|window, values| window.set_select_mode(values[0].object().is_on())),
        );
        self.on_click(&self.copy, |window| window.take(false));
        self.on_click(&self.cut, |window| window.take(true));
        self.on_click(&self.paste, Window::paste);
        self.on_click(&self.preview_btn, Window::toggle_quick_look);
        let more_anchor = self.more_btn.clone();
        self.on_click(&self.more_btn, move |window| window.open_more_menu(&more_anchor));
        self.on_click(&self.trash, Window::to_trash);

        for button in [
            &self.new_btn,
            &self.select_btn,
            &self.copy,
            &self.cut,
            &self.paste,
            &self.preview_btn,
            &self.more_btn,
            &self.trash,
        ] {
            let _ = self.tools.clone().wrap(button);
        }

        // Trash toolbar
        self.on_click(&self.restore, Window::put_back);
        self.on_click(&self.delete, |window| window.ask_delete(false));
        self.on_click(&self.empty_trash, |window| window.ask_delete(true));
        for button in [&self.trash_select_btn, &self.restore, &self.delete, &self.empty_trash] {
            let _ = self.trash_tools.clone().wrap(button);
        }

        // View, Sort & Zoom options bar
        for (mode, label) in [
            (ViewMode::List, "Details"),
            (ViewMode::CompactGrid, "Compact"),
            (ViewMode::Grid, "Grid"),
            (ViewMode::LargeGrid, "Large"),
        ] {
            let b = gtk::button(label).hexpand().never_focused();
            self.on_click(&b, move |window| window.set_view_mode(mode));
            let _ = self.options.clone().wrap(&b);
            self.view_buttons.borrow_mut().push((mode, b));
        }

        let sort_names: Vec<String> = SORTS.iter().map(|(_, name)| (*name).to_string()).collect();
        let sort_pick = gtk::choice(&sort_names, SORTS.iter().position(|(s, _)| *s == self.sort.get()).unwrap_or(0)).hexpand();
        sort_pick.on(
            "notify::selected",
            self.handler(|window, values| {
                let chosen = SORTS[values[0].object().chosen().min(SORTS.len() - 1)].0;
                if window.sort.replace(chosen) != chosen {
                    window.keep_settings();
                    window.sync_sort_headers();
                    window.list();
                }
            }),
        );
        self.sort_dropdown.replace(Some(sort_pick.clone()));

        self.on_click(&self.order_btn, |window| {
            let next = !window.reversed.get();
            window.reversed.set(next);
            window.order_btn.set_button_text(if next { "↓ Reverse" } else { "↑ Normal" });
            window.keep_settings();
            window.sync_sort_headers();
            window.list();
        });

        self.hidden_btn.turn(self.hidden.get());
        self.hidden_btn.on(
            "toggled",
            self.handler(|window, values| {
                let on = values[0].object().is_on();
                if window.hidden.replace(on) != on {
                    window.keep_settings();
                    window.list();
                }
            }),
        );

        let all_btn = gtk::button("Select all").hexpand().never_focused().tooltip("Ctrl+A");
        self.on_click(&all_btn, Window::select_all_toggle);
        let new_win_btn = gtk::button("New window").hexpand().never_focused().tooltip("Ctrl+N");
        self.on_click(&new_win_btn, Window::open_another);

        let _ = self
            .options
            .clone()
            .wrap(&sort_pick)
            .wrap(&self.order_btn)
            .wrap(&self.hidden_btn)
            .wrap(&all_btn)
            .wrap(&new_win_btn);
        self.options.show(false);
        self.sync_view_buttons();

        // Clickable column headers for Details List view
        self.on_click(&self.col_name_btn, |window| window.click_sort_column(Sort::Name));
        self.on_click(&self.col_date_btn, |window| window.click_sort_column(Sort::Newest));
        self.on_click(&self.col_kind_btn, |window| window.click_sort_column(Sort::Kind));
        self.on_click(&self.col_size_btn, |window| window.click_sort_column(Sort::Largest));
        let _ = self
            .list_header
            .clone()
            .with(&self.col_name_btn)
            .with(&self.col_date_btn)
            .with(&self.col_kind_btn)
            .with(&self.col_size_btn);
        self.sync_sort_headers();

        // Search bar + Kind Filter Chips
        self.search.on("search-changed", self.handler(|window, _| window.search_now()));
        self.search_scope_btn.on(
            "toggled",
            self.handler(|window, values| {
                window.search_everywhere.set(values[0].object().is_on());
                window.search_now();
            }),
        );
        let close_search = gtk::icon_button("window-close-symbolic").class("ends").tooltip("Close search (Esc)").never_focused();
        self.on_click(&close_search, |window| window.show_search(false));
        let search_top = gtk::row(6)
            .class("files-bar")
            .with(&self.search)
            .with(&self.search_scope_btn)
            .with(&close_search);

        let chips_row = gtk::row(6).class("files-chips");
        for (filter, label) in Filter::ALL {
            let chip = gtk::button(label).never_focused();
            chip.set_class("suggested-action", filter == Filter::All);
            self.on_click(&chip, move |window| window.set_search_filter(filter));
            let _ = chips_row.clone().with(&chip);
            self.filter_buttons.borrow_mut().push((filter, chip));
        }
        let chips_scroll = gtk::row_scroller(&chips_row);
        let _ = self.search_bar.clone().with(&search_top).with(&chips_scroll);
        self.search_bar.show(false);

        // Background job progress bar
        let stop_btn = gtk::button("Stop").class("ends").never_focused();
        self.on_click(&stop_btn, |window| {
            if let Some(work) = &*window.working.borrow() {
                work.stop.store(true, Ordering::Relaxed);
            }
        });
        let _ = self
            .work_bar
            .clone()
            .with(&gtk::column(4).hexpand().with(&self.work_text).with(&self.meter))
            .with(&stop_btn);
        self.work_bar.show(false);

        // File grid / list view + empty background menus + drop target + zoom gestures
        self.cells.chosen.on("selection-changed", self.handler(|window, _| window.show_choice()));
        self.cells.view.on("activate", self.handler(|window, values| window.open_at(values[1].uint() as usize)));
        self.make_cells();

        let scroller = gtk::scroller(&self.cells.view, false).hexpand().vexpand();
        self.attach_view_interactions(&scroller);

        let inside = gtk::overlay(&scroller);
        inside.add_overlay(&self.empty);

        let left_browser = gtk::column(0)
            .vexpand()
            .hexpand()
            .with(&self.list_header)
            .with(&inside.vexpand());
        let _ = self.browser_box.clone().with(&left_browser).with(&self.inspector.pane);

        // Resize watcher adapts Details columns, button labels, and Inspector layout cleanly.
        let sizer = gtk_app::area().size(0, 0).hexpand();
        // Not at once: what changes while GTK gives out the room stays too wide.
        sizer.on("resize", self.handler(|window, _| window.later(0, Window::on_window_resized)));

        let _ = self
            .browse_page
            .clone()
            .with(&self.path_bar)
            .with(&self.search_bar)
            .with(&self.options)
            .with(&self.tools)
            .with(&self.trash_tools)
            .with(&self.ask)
            .with(&sizer)
            .with(&self.browser_box)
            .with(&self.work_bar)
            .with(&self.about);

        self.inspector.connect(self);
        self.main_stack.add_page(&self.browse_page);
        self.main_stack.add_page(&self.inspector.quick_page);
        self.main_stack.show_page(&self.browse_page);

        let stack_overlay = gtk::overlay(&self.main_stack);
        stack_overlay.add_overlay(&self.back_layer);
        self.attach_back_edge_swipe(&stack_overlay);

        let _ = self.menu_host.clone().with(&self.tabs_bar).with(&stack_overlay);
        self.toasts.set_toast_child(&self.menu_host);

        let side_scroller = gtk::scroller(&self.side, false).class("sidebar-pane");
        self.split.set_parts(&side_scroller, &self.toasts);
        self.split.set_class("ashlar-body", true);
        self.split.ties("show-sidebar", &sections, "active", true);
        // Single AdwWindow breakpoint so libadwaita never unsets `collapsed` on narrower split-screen sizes!
        self.window.while_window("max-width: 860sp", &self.split, "collapsed", true);
        self.window.set_content(&gtk_app::below_bar(&bar, &self.split));
        self.window.fills_upright_screen();

        self.clipboard.on(
            "changed",
            self.handler(|window, _| {
                window.read_cut();
                window.show_choice();
            }),
        );

        // Global keyboard shortcuts & mouse side Back/Forward buttons
        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| {
            me.upgrade().is_some_and(|window| window.pressed(values[1].uint(), values[3].flags()))
        });
        self.window.add_controller(keys);

        let mouse_nav = gtk_app::any_click_gesture();
        mouse_nav.on(
            "pressed",
            self.handler(|window, values| {
                let g = values[0].object();
                match g.button_used() {
                    8 => {
                        g.claim();
                        window.go_back();
                    }
                    9 => {
                        g.claim();
                        window.go_forward();
                    }
                    _ => {}
                }
            }),
        );
        self.window.add_controller(mouse_nav);

        self.look_for_drives();
        self.every(2000, |window| {
            if window.window.is_active() {
                window.look_for_drives();
            }
        });
    }

    fn attach_view_interactions(&self, scroller: &Object) {
        // Empty-area right-click & finger long-press open the folder background context menu.
        let bg_right = gtk::right_click_gesture();
        let view_for_right = scroller.clone();
        bg_right.on(
            "pressed",
            self.handler(move |window, values| {
                let (x, y) = (values[2].double(), values[3].double());
                let host = view_for_right.clone();
                window.later(1, move |window| {
                    if !window.cell_menu_claimed.replace(false) {
                        window.popup_background_menu(&host, (x, y));
                    }
                });
            }),
        );
        scroller.add_controller(bg_right);

        let bg_hold = gtk::long_press_gesture();
        bg_hold.only_fingers();
        let view_for_hold = scroller.clone();
        bg_hold.on(
            "pressed",
            self.handler(move |window, values| {
                let (x, y) = (values[1].double(), values[2].double());
                let host = view_for_hold.clone();
                window.later(1, move |window| {
                    if !window.cell_menu_claimed.replace(false) {
                        window.popup_background_menu(&host, (x, y));
                    }
                });
            }),
        );
        scroller.add_controller(bg_hold);

        // Dropping files from another window or external app into the current folder
        let me_drop = self.me.clone();
        let area = scroller.faint();
        gtk_app::drop_files_at(scroller, move |paths, copy, at| {
            let (Some(window), Some(area)) = (me_drop.upgrade(), area.get()) else { return };
            match (window.folder_below(&area, at), window.place()) {
                (Some((_, folder)), _) => window.drop_into_folder(paths, folder, copy),
                (None, Place::Folder(folder)) => window.drop_into_folder(paths, folder, copy),
                _ => window.toast("Drop them on a folder."),
            }
        });
        let (me_held, area) = (self.me.clone(), scroller.faint());
        gtk_app::while_dragged(scroller, move |at| {
            let (Some(window), Some(area)) = (me_held.upgrade(), area.get()) else { return };
            let dragging = window.dragging.borrow();
            let below = at
                .and_then(|at| window.folder_below(&area, at))
                .filter(|(_, folder)| !dragging.contains(folder))
                .map(|(cell, _)| cell);
            for (cell, look) in window.looks.borrow().iter() {
                look.whole.set_class("drop-hover", Some(*cell) == below);
            }
        });

        // Ctrl + Mouse Wheel zooms view modes smoothly
        let wheel = gtk::scroll_controller();
        let me_wheel = self.me.clone();
        wheel.on("scroll", move |values| {
            if gtk::modifiers() & 4 == 0 {
                return false;
            }
            let dy = values[2].double();
            if let Some(window) = me_wheel.upgrade()
                && dy.abs() > 0.05
            {
                window.zoom_view(if dy < 0.0 { 1 } else { -1 });
                return true;
            }
            false
        });
        scroller.add_controller(wheel);

        // Two-finger pinch gesture zooms grid/list density
        let pinch = gtk_app::pinch_gesture();
        pinch.on(
            "scale-changed",
            self.handler(|window, values| {
                let scale = values[1].double();
                let base = window.pinch_base.get().unwrap_or_else(|| {
                    let now = window.view_mode.get();
                    window.pinch_base.set(Some(now));
                    now
                });
                let target = if scale > 1.32 {
                    base.step(1)
                } else if scale < 0.74 {
                    base.step(-1)
                } else {
                    base
                };
                if target != window.view_mode.get() {
                    window.set_view_mode(target);
                }
            }),
        );
        pinch.on("end", self.handler(|window, _| window.pinch_base.set(None)));
        scroller.add_controller(pinch);
    }

    /// The folder shown at this place of `area`, and its cell
    fn folder_below(&self, area: &Object, at: (f64, f64)) -> Option<(usize, PathBuf)> {
        if self.place() == Place::Trash {
            return None;
        }
        let looks = self.looks.borrow();
        let (cell, look) = looks.iter().filter(|(_, look)| look.at.is_some()).find(|(_, look)| {
            let (x, y) = look.whole.from_window(area, at);
            x > 0.0 && y > 0.0 && x < f64::from(look.whole.width()) && y < f64::from(look.whole.height())
        })?;
        let entry = self.entry_at(look.at?).filter(|entry| entry.folder)?;
        Some((*cell, entry.path))
    }

    fn attach_back_edge_swipe(&self, host: &Object) {
        let swipe = gtk::first(gtk::drag_gesture());
        swipe.on(
            "drag-begin",
            self.handler(|window, values| {
                let (sx, sy) = (values[1].double(), values[2].double());
                let can_back = window.inspector.quick_open.get() || window.can_go_back();
                if !can_back || !store_details::back_edge_start(sx) {
                    values[0].object().leave();
                    return;
                }
                window.back_start_y.set(sy);
                window.back_active.set(true);
            }),
        );
        swipe.on(
            "drag-update",
            self.handler(|window, values| {
                if !window.back_active.get() {
                    return;
                }
                let (dx, dy) = (values[1].double(), values[2].double());
                if store_details::should_claim_back_edge(dx, dy) {
                    values[0].object().claim();
                }
                let h = f64::from(window.back_layer.height());
                if let Some(pose) = store_details::back_arrow_pose(window.back_start_y.get(), dx, dy, h) {
                    window.back_layer.place(&window.back_arrow, pose.x, pose.y, 1.0, 1.0);
                    window.back_arrow.set_opacity(pose.opacity);
                    window.back_arrow.set_class("ready", pose.ready);
                    window.back_arrow.set_shown(true);
                } else {
                    window.back_arrow.set_shown(false);
                }
            }),
        );
        swipe.on(
            "drag-end",
            self.handler(|window, values| {
                if !window.back_active.replace(false) {
                    return;
                }
                window.back_arrow.set_class("ready", false);
                window.back_arrow.set_shown(false);
                let (dx, dy) = (values[1].double(), values[2].double());
                if store_details::back_edge_commit(dx, dy) {
                    if window.inspector.quick_open.get() {
                        window.close_quick_look();
                    } else {
                        window.go_back();
                    }
                }
            }),
        );
        swipe.on(
            "cancel",
            self.handler(|window, _| {
                window.back_active.set(false);
                window.back_arrow.set_class("ready", false);
                window.back_arrow.set_shown(false);
            }),
        );
        host.add_controller(swipe);
    }

    // ---- Popover positioning helpers

    pub(crate) fn popup_from(&self, widget: &Object, (x, y): (f64, f64), content: &Object) {
        let (hx, hy) = self.menu_host.from_window(widget, (x, y));
        self.popover.popup_at(content, hx.round() as i32, hy.round() as i32);
    }

    pub(crate) fn popup_below(&self, anchor: &Object, content: &Object) {
        let (hx, hy) = self.menu_host.from_window(anchor, (anchor.width() as f64 * 0.5, f64::from(anchor.height())));
        self.popover.popup_at(content, hx.round() as i32, hy.round() as i32);
    }

    pub(crate) fn toast(&self, text: &str) {
        self.toasts.clear_toasts();
        self.toasts.add_toast(text);
    }

    // ---- Persistent settings, favorites & tags

    fn keep_settings(&self) {
        let sort = SORTS.iter().find(|(s, _)| *s == self.sort.get()).map_or("Name", |(_, name)| *name);
        let favs = files::favorites_to_json(&self.favorites.borrow());
        let data = object([
            ("view", self.view_mode.get().name().into()),
            ("sort", sort.into()),
            ("reversed", self.reversed.get().into()),
            ("hidden", self.hidden.get().into()),
            ("favorites", favs),
        ]);
        let _ = std::fs::write(settings_file(), data.to_string());
    }

    fn keep_tags(&self) {
        let _ = std::fs::write(tags_file(), files::tags_to_json(&self.tags.borrow()).to_string());
    }

    pub(crate) fn tag_of(&self, path: &Path) -> Option<TagColor> {
        self.tags.borrow().get(path).copied()
    }

    pub(crate) fn move_tag_path(&self, old: &Path, new: &Path) {
        let mut tags = self.tags.borrow_mut();
        if let Some(color) = tags.remove(old) {
            tags.insert(new.to_path_buf(), color);
            drop(tags);
            self.keep_tags();
        }
    }

    pub(crate) fn apply_tag(&self, paths: &[PathBuf], color: Option<TagColor>) {
        if paths.is_empty() {
            return;
        }
        {
            let mut tags = self.tags.borrow_mut();
            for path in paths {
                match color {
                    Some(c) => {
                        tags.insert(path.clone(), c);
                    }
                    None => {
                        tags.remove(path);
                    }
                }
            }
        }
        self.keep_tags();
        self.refresh_visible_tags();
        self.refresh_inspector();
        if matches!(self.place(), Place::Tagged(_)) {
            self.list();
        }
    }

    fn refresh_visible_tags(&self) {
        let tags = self.tags.borrow();
        for look in self.looks.borrow().values() {
            let symbol = tags.get(&look.path).copied().map_or("", TagColor::symbol);
            look.tag_badge.set_text(symbol);
            look.tag_badge.show(!symbol.is_empty());
        }
    }

    pub(crate) fn is_favorite(&self, folder: &Path) -> bool {
        self.favorites.borrow().iter().any(|fav| fav == folder)
    }

    pub(crate) fn toggle_favorite(&self, folder: &Path) {
        let removed = {
            let mut favs = self.favorites.borrow_mut();
            if let Some(pos) = favs.iter().position(|fav| fav == folder) {
                favs.remove(pos);
                true
            } else {
                favs.push(folder.to_path_buf());
                false
            }
        };
        self.keep_settings();
        self.show_side();
        self.refresh_inspector();
        self.toast(&format!(
            "{} {}",
            if removed { "Removed from Favorites:" } else { "Pinned to Favorites:" },
            files::name_of(folder)
        ));
    }

    // ---- Keyboard shortcuts

    fn pressed(&self, key: u32, held: u32) -> bool {
        const SHIFT: u32 = 1;
        const CONTROL: u32 = 4;
        const ALT: u32 = 8;
        let (shift, control, alt) = (held & SHIFT != 0, held & CONTROL != 0, held & ALT != 0);

        // Escape dismisses prompts, address editor, Quick Look, touch Select mode, search, or selection.
        if key == 0xff1b {
            if self.asked.borrow().is_some() {
                self.end_question();
            } else if self.address_editing.get() {
                self.show_address_editor(false);
            } else if self.inspector.quick_open.get() {
                self.close_quick_look();
            } else if self.select_mode.get() {
                self.set_select_mode(false);
                self.clear_selection();
            } else if self.search_bar.is_visible() {
                self.show_search(false);
            } else {
                self.clear_selection();
            }
            return true;
        }

        if control && matches!(char::from_u32(key).map(|c| c.to_ascii_lowercase()), Some('l')) {
            self.show_address_editor(true);
            return true;
        }
        if key == 0xffc3 {
            // F6 -> Address bar
            self.show_address_editor(!self.address_editing.get());
            return true;
        }
        if control && matches!(char::from_u32(key).map(|c| c.to_ascii_lowercase()), Some('f')) {
            self.show_search(true);
            return true;
        }
        if control && shift && matches!(char::from_u32(key).map(|c| c.to_ascii_lowercase()), Some('g')) {
            self.show_address_editor(true);
            return true;
        }
        if control && key == 0xff09 {
            // Ctrl+Tab / Ctrl+Shift+Tab
            self.step_tab(if shift { -1 } else { 1 });
            return true;
        }
        if control && key == 0xff56 {
            // Ctrl+PageDown
            self.step_tab(1);
            return true;
        }
        if control && key == 0xff55 {
            // Ctrl+PageUp
            self.step_tab(-1);
            return true;
        }

        // Leave typing keys to active text entries.
        if self.window.is_typing() {
            return false;
        }

        // Inside Quick Look, Space closes and Left/Right flip items.
        if self.inspector.quick_open.get() {
            match key {
                0x0020 => {
                    self.close_quick_look();
                    return true;
                }
                0xff51 => {
                    self.step_quick_look(-1);
                    return true;
                }
                0xff53 => {
                    self.step_quick_look(1);
                    return true;
                }
                _ => {}
            }
        }

        if !control && !alt && key == 0x0020 {
            self.toggle_quick_look();
            return true;
        }

        if alt && (key == 0xff0d || key == 0xff8d) {
            // Alt+Enter -> Properties / Inspector
            self.toggle_inspector();
            return true;
        }

        if control && !shift && !alt && matches!(key, 0x61 | 0x41) {
            // Also when no file has the keyboard, as after an undo
            self.cells.choose_all(true);
            return true;
        }

        let in_trash = self.place() == Place::Trash;
        match key {
            0xffff if in_trash => self.ask_delete(false),
            0xffff => self.to_trash(),
            0xffbf => self.ask_name(), // F2
            0xffc2 => self.list(),     // F5
            0xff08 => self.go_up(),    // Backspace
            0xff51 if alt => self.go_back(),
            0xff53 if alt => self.go_forward(),
            0xff52 if alt => self.go_up(),
            _ if !control => return false,
            _ => match char::from_u32(key).map(|c| c.to_ascii_lowercase()) {
                Some('c') if shift => self.copy_chosen_paths(),
                Some('c') => self.take(false),
                Some('x') => self.take(true),
                Some('v') => self.paste(),
                Some('d') => self.duplicate_chosen(),
                Some('z') => self.take_back(),
                Some('t') => self.new_tab(self.place(), true),
                Some('w') => self.close_tab(self.current_tab.get()),
                Some('i') => self.toggle_inspector(),
                Some('r') => self.list(),
                Some('n') if shift => self.ask_new_folder(),
                Some('n') => self.open_another(),
                Some('h') => self.toggle_hidden(),
                Some('=' | '+') => self.zoom_view(1),
                Some('-') => self.zoom_view(-1),
                Some('0') => self.set_view_mode(ViewMode::Grid),
                Some(digit @ '1'..='9') => {
                    let idx = (digit as usize) - ('1' as usize);
                    if idx < self.tabs.borrow().len() {
                        self.switch_tab(idx);
                    }
                }
                _ => return false,
            },
        }
        true
    }

    // ---- View modes, sorting & touch select mode

    pub(crate) fn view_mode(&self) -> ViewMode {
        self.view_mode.get()
    }

    pub(crate) fn set_view_mode(&self, mode: ViewMode) {
        if self.view_mode.replace(mode) != mode {
            self.keep_settings();
            self.sync_view_buttons();
            self.make_cells();
        }
    }

    fn zoom_view(&self, delta: i32) {
        let next = self.view_mode.get().step(delta);
        self.set_view_mode(next);
    }

    fn sync_view_buttons(&self) {
        let now = self.view_mode.get();
        for (mode, btn) in self.view_buttons.borrow().iter() {
            btn.set_class("suggested-action", *mode == now);
        }
        self.list_header.show(now == ViewMode::List);
    }

    fn on_window_resized(&self) {
        let w = self.window.width();
        if w <= 0 {
            return;
        }
        let compact = w < 620;
        self.new_btn.set_button_text(if compact { "New" } else { "+ New" });
        self.preview_btn.set_button_text(if compact { "View" } else { "Preview" });
        self.more_btn.set_button_text(if compact { "More" } else { "More ⋯" });

        let show_kind = w > 560;
        let show_date = w > 460;
        self.col_kind_btn.show(show_kind);
        self.col_date_btn.show(show_date);
        for look in self.looks.borrow().values() {
            if let Some(col) = &look.col_kind {
                col.show(show_kind);
            }
            if let Some(col) = &look.col_date {
                col.show(show_date);
            }
        }
        self.fit_inspector_layout();
    }

    fn click_sort_column(&self, column: Sort) {
        if self.sort.get() == column {
            let rev = !self.reversed.get();
            self.reversed.set(rev);
            self.order_btn.set_button_text(if rev { "↓ Reverse" } else { "↑ Normal" });
        } else {
            self.sort.set(column);
            self.reversed.set(false);
            self.order_btn.set_button_text("↑ Normal");
            if let Some(drop_down) = &*self.sort_dropdown.borrow() {
                drop_down.choose(SORTS.iter().position(|(s, _)| *s == column));
            }
        }
        self.keep_settings();
        self.sync_sort_headers();
        self.list();
    }

    fn sync_sort_headers(&self) {
        let (sort, rev) = (self.sort.get(), self.reversed.get());
        let arrow = if rev { " ▼" } else { " ▲" };
        for (btn, kind, label) in [
            (&self.col_name_btn, Sort::Name, "Name"),
            (&self.col_date_btn, Sort::Newest, "Modified"),
            (&self.col_kind_btn, Sort::Kind, "Type"),
            (&self.col_size_btn, Sort::Largest, "Size"),
        ] {
            let active = sort == kind;
            btn.set_class("sorted", active);
            btn.set_button_text(&format!("{label}{}", if active { arrow } else { "" }));
            btn.align_button_text();
        }
    }

    pub(crate) fn shows_hidden(&self) -> bool {
        self.hidden.get()
    }

    pub(crate) fn toggle_hidden(&self) {
        let next = !self.hidden.get();
        self.hidden.set(next);
        self.hidden_btn.turn(next);
        self.keep_settings();
        self.list();
    }

    pub(crate) fn is_select_mode(&self) -> bool {
        self.select_mode.get()
    }

    pub(crate) fn set_select_mode(&self, on: bool) {
        if self.select_mode.replace(on) == on {
            return;
        }
        self.select_btn.turn(on);
        self.trash_select_btn.turn(on);
        self.select_btn.set_class("suggested-action", on);
        self.trash_select_btn.set_class("suggested-action", on);
        self.refresh_selection_badges();
        self.show_choice();
    }

    fn refresh_selection_badges(&self) {
        let show = self.select_mode.get();
        for look in self.looks.borrow().values() {
            let chosen = look.at.is_some_and(|at| self.cells.is_chosen(at));
            look.sel_badge.set_text(if chosen { "✓" } else { "○" });
            look.sel_badge.set_class("chosen", chosen);
            look.sel_badge.show(show);
        }
    }

    pub(crate) fn select_all_toggle(&self) {
        let all = self.chosen().len() < self.entries.borrow().len();
        self.cells.choose_all(all);
    }

    pub(crate) fn clear_selection(&self) {
        self.cells.choose_all(false);
    }

    // ---- Multi-Tab management & Navigation

    pub(crate) fn place(&self) -> Place {
        let tabs = self.tabs.borrow();
        let idx = self.current_tab.get().min(tabs.len().saturating_sub(1));
        tabs[idx].place.clone()
    }

    fn can_go_back(&self) -> bool {
        let tabs = self.tabs.borrow();
        let idx = self.current_tab.get().min(tabs.len().saturating_sub(1));
        !tabs[idx].before.is_empty()
    }

    fn can_go_forward(&self) -> bool {
        let tabs = self.tabs.borrow();
        let idx = self.current_tab.get().min(tabs.len().saturating_sub(1));
        !tabs[idx].after.is_empty()
    }

    pub(crate) fn new_tab(&self, place: Place, switch_to: bool) {
        let index = {
            let mut tabs = self.tabs.borrow_mut();
            tabs.push(Tab::new(place));
            tabs.len() - 1
        };
        if switch_to {
            self.current_tab.set(index);
            let target = self.place();
            self.show_place(target, true);
        } else {
            self.rebuild_tabs_bar();
        }
    }

    pub(crate) fn close_tab(&self, index: usize) {
        let len = self.tabs.borrow().len();
        if len <= 1 {
            app::close(&self.window);
            return;
        }
        if index >= len {
            return;
        }
        self.tabs.borrow_mut().remove(index);
        let cur = self.current_tab.get();
        let next = if index < cur {
            cur - 1
        } else if cur >= len - 1 {
            len - 2
        } else {
            cur
        };
        self.current_tab.set(next);
        let place = self.place();
        self.show_place(place, true);
    }

    pub(crate) fn switch_tab(&self, index: usize) {
        let len = self.tabs.borrow().len();
        if index < len && index != self.current_tab.get() {
            self.current_tab.set(index);
            let place = self.place();
            self.show_place(place, true);
        }
    }

    fn step_tab(&self, delta: isize) {
        let len = self.tabs.borrow().len();
        if len <= 1 {
            return;
        }
        let next = (self.current_tab.get() as isize + delta).rem_euclid(len as isize) as usize;
        self.switch_tab(next);
    }

    fn rebuild_tabs_bar(&self) {
        self.tabs_row.empty_box();
        let tabs = self.tabs.borrow();
        if tabs.len() < 2 {
            self.tabs_bar.show(false);
            return;
        }
        let active = self.current_tab.get();
        for (idx, tab) in tabs.iter().enumerate() {
            let label = place_title(&tab.place);
            let inner = gtk::row(6)
                .with(&gtk::icon_or(place_icon(&tab.place), 15, ""))
                .with(&gtk::label(&label).cut_off().at_most(18));
            let tab_btn = gtk::button_with(&inner).class("tab-btn").never_focused();
            tab_btn.set_class("here", idx == active);
            self.on_click(&tab_btn, move |window| window.switch_tab(idx));

            // Middle-click on tab closes it
            let mid = gtk_app::any_click_gesture();
            mid.on(
                "pressed",
                self.handler(move |window, values| {
                    let g = values[0].object();
                    if g.button_used() == 2 {
                        g.claim();
                        window.close_tab(idx);
                    }
                }),
            );
            tab_btn.add_controller(mid);

            // Drop files onto a folder tab to move/copy them into that tab's folder
            if let Place::Folder(folder) = &tab.place {
                let dest = folder.clone();
                let me = self.me.clone();
                gtk_app::drop_files(&tab_btn, move |paths, copy| {
                    if let Some(window) = me.upgrade() {
                        window.drop_into_folder(paths, dest.clone(), copy);
                    }
                });
            }

            let close_btn = gtk::button("✕").class("tab-close").class("ends").tooltip("Close tab (Ctrl+W)").never_focused();
            self.on_click(&close_btn, move |window| window.close_tab(idx));

            let group = gtk::row(2).with(&tab_btn).with(&close_btn);
            let _ = self.tabs_row.clone().with(&group);
        }
        self.tabs_bar.show(true);
    }

    pub(crate) fn go(&self, place: Place) {
        let old = self.place();
        if old == place {
            return self.list();
        }
        {
            let mut tabs = self.tabs.borrow_mut();
            let idx = self.current_tab.get().min(tabs.len().saturating_sub(1));
            if !matches!(old, Place::Found(..)) {
                tabs[idx].before.push(old);
            }
            tabs[idx].after.clear();
            tabs[idx].place = place.clone();
        }
        self.show_place(place, false);
    }

    pub(crate) fn go_to(&self, folder: &Path) {
        self.go(Place::Folder(folder.to_path_buf()));
    }

    pub(crate) fn reveal_in_folder(&self, folder: &Path, target: &Path) {
        self.find.replace(vec![target.to_path_buf()]);
        self.go_to(folder);
    }

    fn go_back(&self) {
        let prev = {
            let mut tabs = self.tabs.borrow_mut();
            let idx = self.current_tab.get().min(tabs.len().saturating_sub(1));
            let popped = tabs[idx].before.pop();
            if let Some(target) = &popped {
                let now = tabs[idx].place.clone();
                if !matches!(now, Place::Found(..)) {
                    tabs[idx].after.push(now);
                }
                tabs[idx].place = target.clone();
            }
            popped
        };
        if let Some(place) = prev {
            self.show_place(place, true);
        }
    }

    fn go_forward(&self) {
        let next = {
            let mut tabs = self.tabs.borrow_mut();
            let idx = self.current_tab.get().min(tabs.len().saturating_sub(1));
            let popped = tabs[idx].after.pop();
            if let Some(target) = &popped {
                let now = tabs[idx].place.clone();
                tabs[idx].before.push(now);
                tabs[idx].place = target.clone();
            }
            popped
        };
        if let Some(place) = next {
            self.show_place(place, true);
        }
    }

    fn go_up(&self) {
        match self.place() {
            Place::Folder(folder) => {
                if let Some(up) = folder.parent() {
                    self.find.replace(vec![folder.clone()]);
                    self.go_to(up);
                }
            }
            Place::Found(folder, ..) => self.go_to(&folder),
            Place::Recent | Place::Tagged(_) | Place::Trash => self.go_to(&home("")),
        }
    }

    fn sync_nav_buttons(&self) {
        self.back_btn.enable(self.can_go_back());
        self.forward_btn.show(self.can_go_forward());
        self.forward_btn.enable(self.can_go_forward());
        let can_up = match self.place() {
            Place::Folder(folder) => folder.parent().is_some(),
            _ => true,
        };
        self.up_btn.enable(can_up);
    }

    fn show_place(&self, place: Place, clear_first: bool) {
        self.close_quick_look();
        self.end_question();
        self.address_editing.set(false);
        if self.select_mode.get() {
            self.set_select_mode(false);
        }
        if !matches!(place, Place::Found(..)) && self.search_bar.is_visible() {
            self.search_bar.show(false);
            self.search_toggle.turn(false);
            self.search.clear_typed();
        }
        let me = self.me.clone();
        let watch = |folder: &Path| {
            gtk_app::watch_folder(folder, move || {
                if let Some(window) = me.upgrade() {
                    window.list_soon();
                }
            })
        };
        self.watched.replace(match &place {
            Place::Folder(folder) => watch(folder),
            Place::Trash => watch(&home(".local/share/Trash/files")),
            Place::Recent | Place::Tagged(_) | Place::Found(..) => None,
        });

        if clear_first || !self.entries.borrow().is_empty() {
            self.show_entries(Vec::new());
            self.empty.set_text("");
        }

        let in_trash = place == Place::Trash;
        self.tools.show(!in_trash);
        self.trash_tools.show(in_trash);

        let name = place_title(&place);
        self.title.set_text(&name);
        self.window.set_title(&format!("{name} — Files"));
        self.sync_nav_buttons();
        self.rebuild_tabs_bar();
        self.show_path(&place);
        self.show_side();
        self.list();
    }

    // ---- Breadcrumbs + Editable Address Bar (`Ctrl+L`)

    fn show_address_editor(&self, edit: bool) {
        if !edit {
            self.address_editing.set(false);
            self.show_path(&self.place());
            self.focus_cells();
            return;
        }
        let current_folder = match self.place() {
            Place::Folder(folder) | Place::Found(folder, ..) => folder,
            _ => home(""),
        };
        self.address_editing.set(true);
        let entry = gtk::text_field("Type a folder path (e.g. ~/Documents or /etc)…").hexpand();
        let text = current_folder.to_string_lossy().into_owned();
        let len = text.chars().count();
        entry.type_in(&text);

        let go_btn = gtk::button("Go").class("suggested-action").never_focused();
        let cancel_btn = gtk::button("Cancel").never_focused();

        let entry_go = entry.clone();
        let base_go = current_folder.clone();
        let navigate = Rc::new(move |window: &Window| {
            let typed = entry_go.typed();
            if typed.trim().is_empty() {
                window.show_address_editor(false);
                return;
            }
            let target = files::resolve_typed_path(&typed, &base_go);
            window.address_editing.set(false);
            window.open(&target);
        });

        let nav_click = navigate.clone();
        self.on_click(&go_btn, move |window| nav_click(window));
        entry.on("activate", self.handler(move |window, _| navigate(window)));
        self.on_click(&cancel_btn, |window| window.show_address_editor(false));

        let row = gtk::row(6).with(&entry).with(&go_btn).with(&cancel_btn);
        self.swap(&self.path_bar, &row);
        entry.focus();
        entry.select_first(len);
    }

    fn show_path(&self, place: &Place) {
        if self.address_editing.get() {
            return;
        }
        self.path_bar.empty_box();
        // These are used again. Their old row can still be there, as long as something holds it.
        for button in [&self.forward_btn, &self.up_btn, &self.new_tab_head] {
            button.leave_box();
        }
        let edit_btn = gtk::icon_button("insert-text-symbolic").tooltip("Type folder address (Ctrl+L)").never_focused();
        self.on_click(&edit_btn, |window| window.show_address_editor(true));
        let refresh_btn = gtk::icon_button("view-refresh-symbolic").tooltip("Refresh (F5)").never_focused();
        self.on_click(&refresh_btn, Window::list);
        let nav_lead = gtk::row(4).with(&self.forward_btn).with(&self.up_btn);
        let nav_tail = gtk::row(4).with(&edit_btn).with(&refresh_btn).with(&self.new_tab_head);

        let folder = match place {
            Place::Folder(folder) | Place::Found(folder, ..) => folder.clone(),
            Place::Trash => {
                let text = "Items in Trash can be restored until permanently deleted.";
                let row = gtk::row(6)
                    .with(&nav_lead)
                    .with(&gtk::label(text).class("dim-label").wrapped().left().hexpand())
                    .with(&nav_tail);
                self.swap(&self.path_bar, &row);
                return;
            }
            Place::Recent => {
                let row = gtk::row(6)
                    .with(&nav_lead)
                    .with(&gtk::label("Recently modified files in Home").class("dim-label").wrapped().left().hexpand())
                    .with(&nav_tail);
                self.swap(&self.path_bar, &row);
                return;
            }
            Place::Tagged(color) => {
                let row = gtk::row(6)
                    .with(&nav_lead)
                    .with(
                        &gtk::label(&format!("{} Items tagged {}", color.symbol(), color.name()))
                            .class("dim-label")
                            .wrapped()
                            .left()
                            .hexpand(),
                    )
                    .with(&nav_tail);
                self.swap(&self.path_bar, &row);
                return;
            }
        };

        let own: PathBuf = home("").components().collect();
        let mut steps: Vec<PathBuf> = folder.ancestors().map(Path::to_path_buf).collect();
        if folder.starts_with(&own) {
            steps.retain(|step| step.starts_with(&own));
        } else if folder.starts_with("/run/media") {
            steps.retain(|step| step.components().count() > 4);
        }

        let mut crumbs = gtk::row(4);
        let last = steps.len().saturating_sub(1);
        for (at, step) in steps.into_iter().rev().enumerate() {
            let name = if step == own {
                "Home".into()
            } else if step == Path::new("/") {
                "This Device".into()
            } else {
                files::name_of(&step)
            };
            let button = gtk::button_with(&gtk::label(&name).cut_off().at_most(22)).never_focused();

            // Allow dropping files onto any ancestor breadcrumb to move/copy them there!
            let drop_dest = step.clone();
            let me_drop = self.me.clone();
            gtk_app::drop_files(&button, move |paths, copy| {
                if let Some(window) = me_drop.upgrade() {
                    window.drop_into_folder(paths, drop_dest.clone(), copy);
                }
            });

            // Middle-click on any breadcrumb opens it in a New Tab!
            let mid_dest = step.clone();
            let mid = gtk_app::any_click_gesture();
            mid.on(
                "pressed",
                self.handler(move |window, values| {
                    let g = values[0].object();
                    if g.button_used() == 2 {
                        g.claim();
                        window.new_tab(Place::Folder(mid_dest.clone()), true);
                    }
                }),
            );
            button.add_controller(mid);

            let go_step = step.clone();
            self.on_click(&button, move |window| window.go_to(&go_step));
            if at < last {
                crumbs = crumbs.with(&button).with(&gtk::label("›").class("dim-label"));
            } else {
                crumbs = crumbs.with(&button.class("suggested-action"));
            }
        }
        let scroller = gtk::row_scroller(&crumbs).hexpand();
        let outer = gtk::row(4).with(&nav_lead).with(&scroller).with(&nav_tail);
        self.swap(&self.path_bar, &outer);
    }

    fn swap(&self, column: &Object, new: &Object) {
        column.empty_box();
        let _ = column.clone().with(new);
    }

    // ---- Sidebar: Quick Access, Favorites, Locations & Drives, Trash, Color Tags

    fn look_for_drives(&self) {
        let mark = files::drives_mark();
        if *self.drives.borrow() != mark {
            self.drives.replace(mark);
            self.show_side();
        }
    }

    fn show_side(&self) {
        self.work(files::drives, |window, drives| {
            window.side.empty_box();
            let here = window.place();

            let make_side_btn = |icon: &str, name: &str, sub: Option<String>, target_place: Option<Place>, call: Box<dyn Fn(&Window)>| {
                let words = if let Some(sub_text) = sub {
                    gtk::column(1)
                        .hexpand()
                        .valign(Align::Center)
                        .with(&gtk::label(name).cut_off().left())
                        .with(&gtk::label(&sub_text).class("side-sub").cut_off().left())
                } else {
                    gtk::column(0).hexpand().valign(Align::Center).with(&gtk::label(name).cut_off().left())
                };
                let row = gtk::row(10).with(&gtk::icon_or(icon, 19, "")).with(&words);
                let button = gtk::button_with(&row).class("flat").hexpand().never_focused();
                button.set_class("here", target_place.as_ref().is_some_and(|p| *p == here));

                if let Some(p_for_mid) = target_place.clone() {
                    let mid = gtk_app::any_click_gesture();
                    mid.on(
                        "pressed",
                        window.handler(move |window, values| {
                            let g = values[0].object();
                            if g.button_used() == 2 {
                                g.claim();
                                window.new_tab(p_for_mid.clone(), true);
                            }
                        }),
                    );
                    button.add_controller(mid);
                }

                window.on_click(&button, move |window| {
                    if window.split.is_drawer() {
                        window.split.show_drawer(false);
                    }
                    call(window);
                });
                button
            };

            let attach_folder_side = |btn: &Object, folder: PathBuf, is_fav: bool| {
                let dest = folder.clone();
                let me = window.me.clone();
                gtk_app::drop_files(btn, move |paths, copy| {
                    if let Some(w) = me.upgrade() {
                        w.drop_into_folder(paths, dest.clone(), copy);
                    }
                });
                let menu_btn = btn.faint();
                let menu_dir = folder;
                window.on_button_hold(btn, move |w| {
                    if let Some(button) = menu_btn.get() {
                        w.popup_side_folder_menu(&button, menu_dir.clone(), is_fav);
                    }
                });
            };

            // 1. Quick Access
            let _ = window.side.clone().with(&gtk::label("Quick Access").class("part").left());
            let recent_btn = make_side_btn(
                "document-open-recent-symbolic",
                "Recent",
                None,
                Some(Place::Recent),
                Box::new(|w| w.go(Place::Recent)),
            );
            let _ = window.side.clone().with(&recent_btn);

            for (name, icon, folder) in files::places() {
                let p = Place::Folder(folder.clone());
                let go_p = p.clone();
                let btn = make_side_btn(icon, &name, None, Some(p), Box::new(move |w| w.go(go_p.clone())));
                attach_folder_side(&btn, folder, false);
                let _ = window.side.clone().with(&btn);
            }

            // 2. Pinned Favorites
            let favs: Vec<PathBuf> = window.favorites.borrow().iter().filter(|p| p.is_dir()).cloned().collect();
            if !favs.is_empty() {
                let _ = window.side.clone().with(&gtk::label("Favorites").class("part").left());
                for fav in favs {
                    let name = files::name_of(&fav);
                    let p = Place::Folder(fav.clone());
                    let go_p = p.clone();
                    let btn = make_side_btn("starred-symbolic", &name, None, Some(p), Box::new(move |w| w.go(go_p.clone())));
                    attach_folder_side(&btn, fav, true);
                    let _ = window.side.clone().with(&btn);
                }
            }

            // 3. Locations & Drives
            let _ = window.side.clone().with(&gtk::label("Locations").class("part").left());
            let root = PathBuf::from("/");
            let root_sub = files::room_of(&root)
                .filter(|(_, total)| *total > 0)
                .map(|(free, total)| format!("{} free of {}", files::size_text(free), files::size_text(total)));
            let root_place = Place::Folder(root.clone());
            let root_go = root_place.clone();
            let root_btn = make_side_btn("drive-harddisk", "This Device", root_sub, Some(root_place), Box::new(move |w| w.go(root_go.clone())));
            attach_folder_side(&root_btn, root, false);
            let _ = window.side.clone().with(&root_btn);

            for drive in drives {
                let sub = match &drive.place {
                    Some(mounted) => files::room_of(mounted)
                        .filter(|(_, total)| *total > 0)
                        .map(|(free, _)| format!("{} free", files::size_text(free))),
                    None if drive.size > 0 => Some(files::size_text(drive.size)),
                    None => None,
                };
                let place = drive.place.clone().map(Place::Folder);
                let open = drive.clone();
                let button = make_side_btn(
                    "drive-removable-media",
                    &drive.name,
                    sub,
                    place,
                    Box::new(move |w| w.open_drive(&open)),
                );
                if let Some(mounted) = &drive.place {
                    attach_folder_side(&button, mounted.clone(), false);
                }
                let row = gtk::row(2).with(&button);
                let row = if drive.place.is_some() {
                    let eject = gtk::icon_button("media-eject-symbolic").tooltip("Safely Eject").never_focused();
                    window.on_click(&eject, move |w| w.eject(&drive));
                    row.with(&eject)
                } else {
                    row
                };
                let _ = window.side.clone().with(&row);
            }

            let trash_btn = make_side_btn("user-trash", "Trash", None, Some(Place::Trash), Box::new(|w| w.go(Place::Trash)));
            let me_trash = window.me.clone();
            gtk_app::drop_files(&trash_btn, move |paths, _| {
                if let Some(w) = me_trash.upgrade() {
                    w.trash_paths(paths);
                }
            });
            let t_anchor = trash_btn.faint();
            window.on_button_hold(&trash_btn, move |w| {
                if let Some(button) = t_anchor.get() {
                    w.popup_side_trash_menu(&button);
                }
            });
            let _ = window.side.clone().with(&trash_btn);

            // 4. Color Tags (compact 1-row Finder tag bar)
            let _ = window.side.clone().with(&gtk::label("Tags").class("part").left());
            let tag_bar = gtk::row(2).even().margins(2, 6, 4);
            for color in TagColor::ALL {
                let tag_place = Place::Tagged(color);
                let dot = gtk::button(color.symbol()).class("flat").class("tag-dot").tooltip(color.name()).never_focused();
                dot.set_class("here", here == tag_place);
                window.on_click(&dot, move |w| {
                    if w.split.is_drawer() {
                        w.split.show_drawer(false);
                    }
                    w.go(Place::Tagged(color));
                });
                let _ = tag_bar.clone().with(&dot.hexpand());
            }
            let _ = window.side.clone().with(&tag_bar);
        });
    }

    fn open_drive(&self, drive: &files::Drive) {
        if let Some(place) = &drive.place {
            return self.go_to(place);
        }
        let device = drive.device.clone();
        self.work(move || files::mount(&device), |window, folder| match folder {
            Ok(folder) => window.go_to(&folder),
            Err(error) => window.toast(&error),
        });
    }

    fn eject(&self, drive: &files::Drive) {
        if self.is_working() {
            return;
        }
        let is_here = drive
            .place
            .as_ref()
            .is_some_and(|top| matches!(self.place(), Place::Folder(here) | Place::Found(here, ..) if here.starts_with(top)));
        if is_here {
            self.go_to(&home(""));
        }
        let (device, name) = (drive.device.clone(), drive.name.clone());
        self.toast(&format!("Writing the last files to {name}…"));
        self.work(move || files::eject(&device), move |window, done| match done {
            Ok(()) => window.toast(&format!("You can take {name} out now.")),
            Err(error) => window.toast(&error),
        });
    }

    // ---- Listing & Cells

    fn list_soon(&self) {
        if !self.listing_soon.replace(true) {
            self.later(350, |window| {
                window.listing_soon.set(false);
                window.list();
            });
        }
    }

    pub(crate) fn list(&self) {
        let number = self.listing.get().wrapping_add(1);
        self.listing.set(number);
        self.stop_search.borrow().store(true, Ordering::Relaxed);
        let (place, hidden, sort, reversed) = (self.place(), self.hidden.get(), self.sort.get(), self.reversed.get());
        let tags_snapshot = self.tags.borrow().clone();
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_search.replace(stop.clone());

        if matches!(place, Place::Found(..) | Place::Recent) {
            self.empty.set_text("Searching…");
        }

        let listed = move || match place {
            Place::Folder(folder) => files::list_ordered(&folder, hidden, sort, reversed),
            Place::Trash => {
                let mut items = files::trash();
                if sort != Sort::Newest || reversed {
                    files::sort_ordered(&mut items, sort, reversed);
                }
                Ok(items)
            }
            Place::Recent => {
                let mut items = files::recent_files(&home(""), hidden, MOST_RECENT, &stop);
                if sort != Sort::Newest || reversed {
                    files::sort_ordered(&mut items, sort, reversed);
                }
                Ok(items)
            }
            Place::Tagged(color) => Ok(files::entries_with_tag(&tags_snapshot, color, hidden, sort, reversed)),
            Place::Found(folder, words, filter) => {
                let mut found = files::search_filtered(&folder, &words, filter, hidden, MOST_FOUND, &stop);
                files::sort_ordered(&mut found, sort, reversed);
                Ok(found)
            }
        };

        self.work(listed, move |window, listed| {
            if window.listing.get() != number {
                return;
            }
            let none = match (&listed, window.place()) {
                (Err(error), _) => format!("This folder cannot be shown: {error}."),
                (_, Place::Folder(_)) => "Nothing is in here yet.".into(),
                (_, Place::Recent) => "No recent files were found.".into(),
                (_, Place::Tagged(color)) => format!("Nothing is tagged {} yet. Right-click or hold any item to tag it.", color.name()),
                (_, Place::Trash) => "The trash is empty.".into(),
                (_, Place::Found(..)) => "Nothing matching your search was found.".into(),
            };
            let entries = listed.unwrap_or_default();
            window.empty.set_text(if entries.is_empty() { &none } else { "" });
            window.show_entries(entries);
            let find = window.find.take();
            if !find.is_empty() {
                window.choose(&find);
            }
            window.show_choice();
        });
    }

    fn show_entries(&self, new: Vec<Entry>) {
        let chosen: HashSet<PathBuf> = self.chosen().into_iter().map(|entry| entry.path).collect();
        let old = self.entries.borrow().clone();
        let start = old.iter().zip(&new).take_while(|(old, new)| old == new).count();
        let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(old, new)| old == new).count();
        let (away, names) = (
            old.len() - start - end,
            new[start..new.len() - end].iter().map(|entry| entry.name.clone()).collect::<Vec<_>>(),
        );
        self.entries.replace(new);
        if away + names.len() == 0 {
            self.refresh_visible_tags();
            self.refresh_selection_badges();
            return;
        }
        self.cells.change(start, away, &names);
        let again: Vec<usize> = (start..start + names.len())
            .filter(|at| chosen.contains(&self.entries.borrow()[*at].path))
            .collect();
        again.into_iter().for_each(|at| self.cells.choose(at, false));
        self.refresh_visible_tags();
        self.refresh_selection_badges();
    }

    fn make_cells(&self) {
        self.looks.borrow_mut().clear();
        let me = self.me.clone();
        let mode = self.view_mode.get();
        let columns = match mode {
            ViewMode::List => 1,
            ViewMode::CompactGrid => 16,
            ViewMode::Grid => 12,
            ViewMode::LargeGrid => 8,
        };
        self.cells.make(columns, move |now, cell| {
            let Some(window) = me.upgrade() else { return };
            match now {
                Use::New => window.new_cell(cell, mode),
                Use::Shown => window.fill_cell(cell, mode),
                Use::Hidden => {
                    if let Some(look) = window.looks.borrow_mut().get_mut(&cell.id()) {
                        window.reader.forget(&look.path);
                        look.path = PathBuf::new();
                        look.at = None;
                    }
                }
                Use::Gone => drop(window.looks.borrow_mut().remove(&cell.id())),
            }
        });
    }

    fn new_cell(&self, cell: &Spot, mode: ViewMode) {
        let icon_px = match mode {
            ViewMode::List => 32,
            ViewMode::CompactGrid => 48,
            ViewMode::Grid => 72,
            ViewMode::LargeGrid => 112,
        };
        let image = gtk_app::image(icon_px);
        let name = gtk::label("");
        let tag_badge = gtk::label("");
        tag_badge.show(false);
        let sel_badge = gtk::label("○").class("sel-mark");
        sel_badge.show(self.select_mode.get());
        let more = gtk::label("").class("more");

        let (whole, col_kind, col_date, col_size) = if mode != ViewMode::List {
            let (cw, ch, max_chars) = match mode {
                ViewMode::CompactGrid => (88, 106, 11),
                ViewMode::Grid => (112, 132, 13),
                ViewMode::LargeGrid => (150, 174, 17),
                ViewMode::List => unreachable!(),
            };
            let pic_overlay = gtk::overlay(&image);
            pic_overlay.add_overlay(&sel_badge.clone().halign(Align::Start).valign(Align::Start));
            pic_overlay.add_overlay(&tag_badge.clone().halign(Align::End).valign(Align::Start));
            let title = name.clone().anywhere().lines_centered().lines_at_most(2).at_most(max_chars);
            (
                gtk::column(6).class("cell").size(cw, ch).with(&pic_overlay).with(&title),
                None,
                None,
                None,
            )
        } else {
            let w = self.window.width();
            let show_kind = w == 0 || w > 560;
            let show_date = w == 0 || w > 460;
            let col_date = gtk::label("").class("col-cell").cut_off().left().at_most(17).size(136, -1);
            let col_kind = gtk::label("").class("col-cell").cut_off().left().at_most(17).size(140, -1);
            let col_size = gtk::label("").class("col-cell").cut_off().left().at_most(10).size(86, -1);
            col_kind.show(show_kind);
            col_date.show(show_date);

            let title_row = gtk::row(6).with(&tag_badge).with(&name.clone().cut_off().hexpand());
            let words = gtk::column(1)
                .hexpand()
                .valign(Align::Center)
                .with(&title_row)
                .with(&more.clone().cut_off());
            let row = gtk::row(10)
                .class("line")
                .with(&sel_badge.clone().valign(Align::Center))
                .with(&image)
                .with(&words)
                .with(&col_date)
                .with(&col_kind)
                .with(&col_size);
            (row, Some(col_kind), Some(col_date), Some(col_size))
        };

        // Finger tap: opens immediately normally, or toggles item selection while Touch Select Mode is active.
        // Middle mouse click on a folder opens it in a New Tab!
        let click = gtk_app::any_click_gesture();
        let at_tap = cell.finder();
        click.on(
            "released",
            self.handler(move |window, values| {
                let gesture = values[0].object();
                let Some(at) = at_tap() else { return };
                if gesture.is_finger() {
                    gesture.claim();
                    window.tapped(at);
                } else if gesture.button_used() == 2
                    && let Some(entry) = window.entry_at(at).filter(|e| e.folder)
                {
                    gesture.claim();
                    window.new_tab(Place::Folder(entry.path), true);
                }
            }),
        );
        whole.add_controller(click);

        // Finger long-press: selects the item and pops up the full touch-friendly Context Menu!
        let hold = gtk::long_press_gesture();
        hold.only_fingers();
        let at_hold = cell.finder();
        let whole_hold = whole.faint();
        hold.on(
            "pressed",
            self.handler(move |window, values| {
                if let Some(at) = at_hold() {
                    values[0].object().claim();
                    window.cell_menu_claimed.set(true);
                    if !window.cells.is_chosen(at) {
                        window.cells.choose(at, !window.select_mode.get());
                    }
                    let (x, y) = (values[1].double(), values[2].double());
                    if let Some(whole) = whole_hold.get() {
                        window.popup_item_menu(&whole, (x, y));
                    }
                }
            }),
        );
        whole.add_controller(hold);

        // Mouse right-click: selects the item (preserving multi-selection if already chosen) and opens Context Menu!
        let right = gtk::right_click_gesture();
        let at_right = cell.finder();
        let whole_right = whole.faint();
        right.on(
            "pressed",
            self.handler(move |window, values| {
                if let Some(at) = at_right() {
                    values[0].object().claim();
                    window.cell_menu_claimed.set(true);
                    if !window.cells.is_chosen(at) {
                        window.cells.choose(at, true);
                    }
                    let (x, y) = (values[2].double(), values[3].double());
                    if let Some(whole) = whole_right.get() {
                        window.popup_item_menu(&whole, (x, y));
                    }
                }
            }),
        );
        whole.add_controller(right);

        // Keep GridView rubberband marquee strictly for empty space: pressing an item disables it
        // for that press/drag so dragging a file or folder feels like Windows/macOS instead of box-selecting.
        let press_guard = gtk::first(gtk_app::any_click_gesture());
        press_guard.on(
            "pressed",
            self.handler(|window, values| {
                let g = values[0].object();
                if !g.is_finger() && g.button_used() == 1 {
                    window.cells.set_rubberband(false);
                }
            }),
        );
        press_guard.on(
            "released",
            self.handler(|window, _| {
                if !window.is_dragging.get() {
                    window.cells.set_rubberband(true);
                }
            }),
        );
        press_guard.on(
            "stopped",
            self.handler(|window, _| {
                if !window.is_dragging.get() {
                    window.cells.set_rubberband(true);
                }
            }),
        );
        whole.add_controller(press_guard);

        // Mouse / Touchpad Drag Source: drags the selected items (or this item if unselected)
        // with a floating preview card and dims the source items while dragging.
        let at_drag = cell.finder();
        let me_drag = self.me.clone();
        let me_preview = self.me.clone();
        let me_state = self.me.clone();
        gtk_app::drag_files_with(
            &whole,
            move |_, _| {
                let Some(window) = me_drag.upgrade() else { return Vec::new() };
                let Some(at) = at_drag() else { return Vec::new() };
                if window.place() == Place::Trash {
                    return Vec::new();
                }
                if !window.cells.is_chosen(at) {
                    window.cells.choose(at, true);
                }
                let paths = window.chosen_paths();
                *window.dragging.borrow_mut() = paths.iter().cloned().collect();
                paths
            },
            move |paths| me_preview.upgrade().and_then(|window| window.drag_preview(paths)),
            move |active| {
                let Some(window) = me_state.upgrade() else { return };
                window.is_dragging.set(active);
                window.cells.set_rubberband(!active);
                if !active {
                    window.dragging.borrow_mut().clear();
                    for look in window.looks.borrow().values() {
                        look.whole.set_class("dragging", false);
                        look.whole.set_class("drop-hover", false);
                    }
                } else {
                    let dragging = window.dragging.borrow();
                    for look in window.looks.borrow().values() {
                        look.whole.set_class("dragging", dragging.contains(&look.path));
                    }
                }
            },
        );

        cell.set_child(&whole);
        self.looks.borrow_mut().insert(
            cell.id(),
            Look {
                whole,
                image,
                name,
                tag_badge,
                sel_badge,
                more,
                col_kind,
                col_date,
                col_size,
                path: PathBuf::new(),
                at: None,
            },
        );
    }

    fn fill_cell(&self, cell: &Spot, mode: ViewMode) {
        let Some(at) = cell.position() else { return };
        let entries = self.entries.borrow();
        let Some(entry) = entries.get(at) else { return };
        let mut looks = self.looks.borrow_mut();
        let Some(look) = looks.get_mut(&cell.id()) else { return };

        look.path = entry.path.clone();
        look.at = Some(at);
        look.name.set_text(&entry.name);
        look.whole.set_class("cut", self.pale.borrow().contains(&entry.path));
        look.whole.set_class("dragging", self.dragging.borrow().contains(&entry.path));
        look.whole.set_tooltip(&entry.name);

        let tag_symbol = self.tags.borrow().get(&entry.path).copied().map_or("", TagColor::symbol);
        look.tag_badge.set_text(tag_symbol);
        look.tag_badge.show(!tag_symbol.is_empty());

        let chosen = self.cells.is_chosen(at);
        look.sel_badge.set_text(if chosen { "✓" } else { "○" });
        look.sel_badge.set_class("chosen", chosen);
        look.sel_badge.show(self.select_mode.get());

        if mode == ViewMode::List {
            let size_str = if entry.folder { "—".into() } else { files::size_text(entry.size) };
            let kind_str = if entry.folder {
                "Folder".into()
            } else {
                gtk_app::kind_of_file(&entry.name)
            };
            let date_str = entry.changed_text();

            if let Some(col) = &look.col_size {
                col.set_text(&size_str);
            }
            if let Some(col) = &look.col_kind {
                col.set_text(&kind_str);
            }
            if let Some(col) = &look.col_date {
                col.set_text(&date_str);
            }

            let origin_folder = entry
                .from
                .as_deref()
                .or((!matches!(self.place(), Place::Folder(_))).then_some(&entry.path))
                .and_then(Path::parent);
            let sub = match origin_folder {
                Some(parent) => format!("in {}", files::name_of(parent)),
                None if entry.link => "Symbolic link".into(),
                None => String::new(),
            };
            look.more.set_text(&sub);
            look.more.show(!sub.is_empty());
        }

        match self.pictures.borrow().get(&entry.path).filter(|(changed, _)| *changed == entry.changed) {
            Some((_, picture)) => look.image.set_small_picture(picture),
            None => {
                look.image.set_file_icon(&entry.name, entry.folder);
                if entry.is_picture() {
                    self.reader.want(entry);
                }
            }
        }
    }

    pub(crate) fn cached_picture(&self, path: &Path, changed: Option<SystemTime>) -> Option<Object> {
        self.pictures
            .borrow()
            .get(path)
            .filter(|(c, _)| *c == changed)
            .map(|(_, tex)| tex.clone())
    }

    fn show_picture(&self, small: &Small) {
        let Some(texture) = gtk::texture_from_pixels(small.width, small.height, &small.pixels) else { return };
        for look in self.looks.borrow().values().filter(|look| look.path == small.path) {
            look.image.set_small_picture(&texture);
        }
        let mut pictures = self.pictures.borrow_mut();
        if pictures.len() >= MOST_PICTURES {
            pictures.clear();
        }
        pictures.insert(small.path.clone(), (small.changed, texture));
    }

    fn drag_preview(&self, paths: &[PathBuf]) -> Option<Object> {
        let first = paths.first()?;
        let entry = self.entries.borrow().iter().find(|e| e.path == *first).cloned();
        let name = entry.as_ref().map_or_else(|| files::name_of(first), |e| e.name.clone());
        let is_folder = entry.as_ref().map_or_else(|| first.is_dir(), |e| e.folder);

        let icon = gtk_app::image(28);
        match entry.as_ref().and_then(|e| self.cached_picture(&e.path, e.changed)) {
            Some(pic) => icon.set_small_picture(&pic),
            None => icon.set_file_icon(&name, is_folder),
        }

        let card = gtk::row(8)
            .class("drag-ghost")
            .with(&icon.valign(Align::Center))
            .with(&gtk::label(&name).class("drag-name").cut_off().at_most(28).valign(Align::Center));
        if paths.len() > 1 {
            let count = gtk::label(&paths.len().to_string()).class("drag-count").valign(Align::Center);
            let _ = card.clone().with(&count);
        }
        Some(card)
    }

    // ---- Choosing and opening

    pub(crate) fn entry_count(&self) -> usize {
        self.entries.borrow().len()
    }

    pub(crate) fn entry_at(&self, index: usize) -> Option<Entry> {
        self.entries.borrow().get(index).cloned()
    }

    pub(crate) fn primary_chosen_index(&self) -> Option<usize> {
        self.cells.all_chosen().into_iter().next()
    }

    pub(crate) fn select_single(&self, at: usize) {
        self.cells.choose(at, true);
        self.cells.go_to(at);
    }

    pub(crate) fn focus_cells(&self) {
        self.cells.view.focus();
    }

    pub(crate) fn chosen(&self) -> Vec<Entry> {
        let entries = self.entries.borrow();
        self.cells.all_chosen().into_iter().filter_map(|at| entries.get(at).cloned()).collect()
    }

    fn chosen_paths(&self) -> Vec<PathBuf> {
        self.chosen().into_iter().map(|entry| entry.path).collect()
    }

    pub(crate) fn select_when_listed(&self, paths: Vec<PathBuf>) {
        self.find.replace(paths);
    }

    fn choose(&self, paths: &[PathBuf]) {
        let all: Vec<usize> = self
            .entries
            .borrow()
            .iter()
            .enumerate()
            .filter(|(_, entry)| paths.contains(&entry.path))
            .map(|(at, _)| at)
            .collect();
        if let Some(first) = all.first() {
            self.cells.choose_all(false);
            all.iter().for_each(|at| self.cells.choose(*at, false));
            self.cells.go_to(*first);
        }
    }

    fn turn_choice(&self, at: usize) {
        if self.cells.is_chosen(at) {
            self.cells.unchoose(at);
        } else {
            self.cells.choose(at, false);
        }
    }

    fn tapped(&self, at: usize) {
        if self.select_mode.get() {
            self.turn_choice(at);
        } else {
            self.open_at(at);
        }
    }

    pub(crate) fn open_at(&self, at: usize) {
        let Some(entry) = self.entries.borrow().get(at).cloned() else { return };
        if self.place() == Place::Trash {
            self.cells.choose(at, true);
            self.toast("Restore it first, then it can be opened.");
        } else if entry.folder {
            self.go_to(&entry.path);
        } else if entry.is_installable() {
            ashlar_native::spawn(&["/usr/local/bin/ashlar-pkg-install", &entry.path.to_string_lossy()]);
        } else if gtk_app::apps_for(&entry.name).is_empty() {
            // Fall back to Quick Look if no external desktop app claims this file!
            self.cells.choose(at, true);
            self.open_quick_look();
        } else {
            gtk_app::open_address(&files::address(&entry.path));
        }
    }

    pub(crate) fn can_paste(&self) -> bool {
        matches!(self.place(), Place::Folder(_))
            && (self.clipboard.holds(files::CLIPBOARD) || self.clipboard.holds("text/uri-list"))
    }

    fn show_choice(&self) {
        let chosen = self.chosen();
        let some = !chosen.is_empty();
        for button in [&self.copy, &self.cut, &self.trash, &self.restore, &self.delete] {
            button.enable(some);
        }
        let in_folder = matches!(self.place(), Place::Folder(_));
        self.new_btn.enable(in_folder);
        self.paste.enable(self.can_paste());
        self.preview_btn.enable(some && self.place() != Place::Trash);
        self.empty_trash.enable(!self.entries.borrow().is_empty());

        let sel_label = if self.select_mode.get() {
            if chosen.is_empty() {
                "✓ Done".to_string()
            } else {
                format!("✓ Done ({})", chosen.len())
            }
        } else {
            "Select".to_string()
        };
        self.select_btn.set_button_text(&sel_label);
        self.trash_select_btn.set_button_text(&sel_label);
        if self.select_mode.get() {
            self.refresh_selection_badges();
        }

        let size = || files::size_text(chosen.iter().map(|entry| entry.size).sum());
        let text = match &chosen[..] {
            [] => {
                let all = many(self.entries.borrow().len());
                let room = if let Place::Folder(folder) = self.place() { files::room_of(&folder) } else { None };
                match room.filter(|(_, total)| *total > 0) {
                    Some((free, total)) => format!("{all}  ·  {} free of {}", files::size_text(free), files::size_text(total)),
                    None => all,
                }
            }
            [entry] if entry.folder => format!("{}  ·  Folder  ·  {}", entry.name, entry.changed_text()),
            [entry] => format!(
                "{}  ·  {}  ·  {}  ·  {}",
                entry.name,
                size(),
                gtk_app::kind_of_file(&entry.name),
                entry.changed_text()
            ),
            several if several.iter().any(|entry| entry.folder) => format!("{} selected", several.len()),
            several => format!("{} selected  ·  {}", several.len(), size()),
        };
        self.about.set_text(&text);
        self.refresh_inspector();
    }

    // ---- Search & Kind Filter Chips

    fn show_search(&self, show: bool) {
        if show {
            if self.place() == Place::Trash {
                self.search_toggle.turn(false);
                return;
            }
            self.search_bar.show(true);
            self.search_toggle.turn(true);
            self.search.focus();
            return;
        }
        self.search.clear_typed();
        self.search_filter.set(Filter::All);
        for (f, btn) in self.filter_buttons.borrow().iter() {
            btn.set_class("suggested-action", *f == Filter::All);
        }
        self.search_bar.show(false);
        self.search_toggle.turn(false);
        let folder = matches!(self.place(), Place::Found(..)).then(|| self.search_base());
        if let Some(folder) = folder {
            {
                let mut tabs = self.tabs.borrow_mut();
                let idx = self.current_tab.get().min(tabs.len().saturating_sub(1));
                tabs[idx].before.pop_if(|before| *before == Place::Folder(folder.clone()));
                tabs[idx].place = Place::Folder(folder.clone());
            }
            self.show_place(Place::Folder(folder), false);
        }
        self.focus_cells();
    }

    fn set_search_filter(&self, filter: Filter) {
        self.search_filter.set(filter);
        for (f, btn) in self.filter_buttons.borrow().iter() {
            btn.set_class("suggested-action", *f == filter);
        }
        self.search_now();
    }

    /// The folder where the search began. With "Everywhere" that is not the one that is searched.
    fn search_base(&self) -> PathBuf {
        match self.place() {
            Place::Folder(folder) => folder,
            Place::Found(folder, ..) => {
                let tabs = self.tabs.borrow();
                match tabs.get(self.current_tab.get()).and_then(|tab| tab.before.last()) {
                    Some(Place::Folder(before)) => before.clone(),
                    _ => folder,
                }
            }
            _ => home(""),
        }
    }

    fn search_now(&self) {
        let words = self.search.typed().trim().to_string();
        let filter = self.search_filter.get();
        let place = self.place();
        let base_folder = self.search_base();
        let search_root = if self.search_everywhere.get() { home("") } else { base_folder.clone() };

        if words.is_empty() && filter == Filter::All {
            if matches!(place, Place::Found(..)) {
                let restore = base_folder;
                {
                    let mut tabs = self.tabs.borrow_mut();
                    let idx = self.current_tab.get().min(tabs.len().saturating_sub(1));
                    tabs[idx].before.pop_if(|before| *before == Place::Folder(restore.clone()));
                    tabs[idx].place = Place::Folder(restore.clone());
                }
                self.show_place(Place::Folder(restore), false);
            }
            return;
        }
        let next = Place::Found(search_root, words, filter);
        if next != place {
            self.go(next);
        }
    }

    // ---- Questions & Prompts

    fn question(&self, text: &str, field: Option<&Object>, answers: Vec<(String, &str, Box<dyn Fn(&Window)>)>) {
        let row = gtk_app::wrapping_row(8).class("files-ask").wrap(&gtk::label(text).wrapped().left().hexpand());
        let mut row = if let Some(field) = field { row.wrap(field) } else { row };
        for (name, class, call) in answers {
            let button = gtk::button(&name).class(class).hexpand();
            self.on_click(&button, move |window| {
                window.end_question();
                call(window);
            });
            row = row.wrap(&button);
        }
        let cancel = gtk::button("Cancel").hexpand();
        self.on_click(&cancel, Window::end_question);
        let row = row.wrap(&cancel);
        self.show_custom_question(row);
    }

    pub(crate) fn show_custom_question(&self, row: Object) {
        self.swap(&self.ask, &row);
        self.asked.replace(Some(row));
    }

    pub(crate) fn end_question(&self) {
        if self.asked.take().is_some() {
            self.ask.empty_box();
            self.focus_cells();
        }
    }

    pub(crate) fn question_name(
        &self,
        text: &str,
        name: &str,
        chosen: usize,
        button: &str,
        call: impl Fn(&Window, &str) -> Result<(), String> + 'static,
    ) {
        let field = gtk::text_field("Name").hexpand();
        field.type_in(name);
        let typed = field.clone();
        let call = Rc::new(move |window: &Window| {
            if let Err(error) = call(window, typed.typed().trim()) {
                window.toast(&error);
            } else {
                window.end_question();
            }
        });
        let row = gtk_app::wrapping_row(8).class("files-ask").wrap(&gtk::label(text).wrapped().left()).wrap(&field);
        let done = gtk::button(button).class("suggested-action").hexpand();
        let now = call.clone();
        self.on_click(&done, move |window| now(window));
        field.on("activate", self.handler(move |window, _| call(window)));
        let cancel = gtk::button("Cancel").hexpand();
        self.on_click(&cancel, Window::end_question);
        let row = row.wrap(&done).wrap(&cancel);
        self.show_custom_question(row);
        field.focus();
        field.select_first(chosen);
    }

    pub(crate) fn ask_new_folder(&self) {
        let Place::Folder(folder) = self.place() else { return };
        let name = files::name_of(&files::free_name(&folder.join("New folder")));
        let letters = name.chars().count();
        self.question_name("Name of the new folder", &name, letters, "Create", move |window, name| {
            let made = files::make_folder(&folder, name)?;
            window.undo.replace(vec![Undo::Made(made.clone())]);
            window.find.replace(vec![made]);
            window.list();
            Ok(())
        });
    }

    pub(crate) fn ask_name(&self) {
        let chosen = self.chosen();
        if chosen.is_empty() || self.place() == Place::Trash {
            return;
        }
        if chosen.len() > 1 {
            let paths = chosen.into_iter().map(|e| e.path).collect();
            self.ask_batch_rename(paths);
            return;
        }
        let entry = &chosen[0];
        let stem = if entry.folder { entry.name.len() } else { files::stem_length(&entry.name) };
        let (letters, path) = (entry.name[..stem].chars().count(), entry.path.clone());
        self.question_name("New name", &entry.name, letters, "Rename", move |window, name| {
            let now = files::rename(&path, name)?;
            if now != path {
                window.move_tag_path(&path, &now);
                window.undo.replace(vec![Undo::Moved(now.clone(), path.clone())]);
            }
            window.find.replace(vec![now]);
            window.list();
            Ok(())
        });
    }

    pub(crate) fn ask_app(&self) {
        let chosen = self.chosen();
        let [entry] = &chosen[..] else { return };
        let mut answers: Vec<(String, &str, Box<dyn Fn(&Window)>)> = Vec::new();
        if !matches!(self.place(), Place::Folder(_))
            && let Some(folder) = entry.path.parent()
        {
            let (folder, path) = (folder.to_path_buf(), entry.path.clone());
            answers.push((
                "Show in folder".into(),
                "suggested-action",
                Box::new(move |window| window.reveal_in_folder(&folder, &path)),
            ));
        }
        if !entry.folder {
            for (name, app_obj) in gtk_app::apps_for(&entry.name) {
                let (address, shown) = (files::address(&entry.path), name.clone());
                answers.push((
                    name,
                    "app",
                    Box::new(move |window| {
                        if !gtk_app::open_with(&app_obj, std::slice::from_ref(&address)) {
                            window.toast(&format!("{shown} could not be started."));
                        }
                    }),
                ));
            }
        }
        let text = if answers.is_empty() { "No app here opens this." } else { "Open with" };
        self.question(text, None, answers);
    }

    pub(crate) fn ask_delete(&self, all: bool) {
        let chosen = if all { self.entries.borrow().clone() } else { self.chosen() };
        if chosen.is_empty() || self.place() != Place::Trash {
            return;
        }
        let what = if let [entry] = &chosen[..] { entry.name.clone() } else { many(chosen.len()) };
        let paths: Vec<PathBuf> = chosen.into_iter().map(|entry| entry.path).collect();
        let delete = move |window: &Window| {
            let paths = paths.clone();
            window.run("Deleting…", move |_| files::delete_forever(&paths), |window, outcome| {
                window.toast(&format!("Deleted {}", many(outcome.done)));
            });
        };
        self.question(
            &format!("Delete {what} forever? Nobody can bring this back."),
            None,
            vec![("Delete forever".into(), "destructive-action", Box::new(delete))],
        );
    }

    // ---- File operations, Drag-and-Drop, Archives, Undo & Desktop integration

    fn is_working(&self) -> bool {
        let working = self.working.borrow().is_some();
        if working {
            self.toast("Something is still being copied, moved or unpacked. Please wait for it.");
        }
        working
    }

    pub(crate) fn has_undo(&self) -> bool {
        !self.undo.borrow().is_empty()
    }

    pub(crate) fn record_undo(&self, steps: Vec<Undo>) {
        if !steps.is_empty() {
            self.undo.replace(steps);
        }
    }

    fn run(&self, text: &str, job: impl FnOnce(&Work) -> Outcome + Send + 'static, done: impl FnOnce(&Window, &Outcome) + 'static) {
        if self.is_working() {
            return;
        }
        let work = Arc::new(Work::default());
        self.working.replace(Some(work.clone()));
        app::set_busy(true);
        let text = text.to_string();
        let (me, shown, mut waited) = (self.me.clone(), work.clone(), 0);
        gtk::every(200, move || {
            let Some(window) = me
                .upgrade()
                .filter(|window| window.working.borrow().as_ref().is_some_and(|now| Arc::ptr_eq(now, &shown)))
            else {
                return false;
            };
            waited += 1;
            if waited >= 2 {
                let (all, done_bytes) = (shown.all.load(Ordering::Relaxed), shown.done.load(Ordering::Relaxed));
                let far = if all > 0 {
                    format!("  ·  {} of {}", files::size_text(done_bytes.min(all)), files::size_text(all))
                } else {
                    String::new()
                };
                let now = shown.now();
                let last = if all > 0 && done_bytes >= all { "Finishing…" } else { &now };
                window.work_text.set_text(&format!("{text} {last}{far}…"));
                window.meter.set_meter(if all > 0 { done_bytes as f64 / all as f64 } else { 0.0 }.min(1.0));
                window.meter.show(all > 0);
                window.work_text.set_class("wait-text", all == 0);
                window.work_bar.show(true);
            }
            true
        });
        self.work(
            move || job(&work),
            |window, mut outcome| {
                window.working.replace(None);
                window.work_bar.show(false);
                for step in &outcome.undo {
                    if let Undo::Moved(now, old) = step {
                        window.move_tag_path(old, now);
                    }
                }
                if !outcome.undo.is_empty() {
                    window.undo.replace(std::mem::take(&mut outcome.undo));
                }
                if outcome.done > 0 {
                    done(window, &outcome);
                }
                if let Some(error) = outcome.errors.first() {
                    let more = if outcome.errors.len() > 1 {
                        format!(" (and {} more)", outcome.errors.len() - 1)
                    } else {
                        String::new()
                    };
                    window.toast(&format!("{error}{more}"));
                }
                window.list();
                app::set_busy(false);
            },
        );
    }

    pub(crate) fn told(&self, text: &str) {
        let me = self.me.clone();
        // Only the newest: "Undo" always takes back the last thing.
        self.toasts.clear_toasts();
        self.toasts.add_toast_with(text, "Undo", move || {
            if let Some(window) = me.upgrade() {
                window.take_back();
            }
        });
    }

    pub(crate) fn take_back(&self) {
        if self.undo.borrow().is_empty() || self.is_working() {
            return;
        }
        let steps = self.undo.take();
        for step in steps.iter().rev() {
            if let Undo::Moved(now, before) = step {
                self.move_tag_path(now, before);
            }
        }
        self.run("Undoing", move |_| files::undo(steps), |window, _| window.toast("Undone"));
    }

    pub(crate) fn to_trash(&self) {
        let paths = self.chosen_paths();
        self.trash_paths(paths);
    }

    fn trash_paths(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.place() == Place::Trash {
            return;
        }
        self.close_quick_look();
        self.run("Moving to the trash", move |_| files::trash_all(&paths), |window, outcome| {
            window.told(&format!("Moved {} to the trash", many(outcome.done)));
        });
    }

    pub(crate) fn put_back(&self) {
        let paths = self.chosen_paths();
        if !paths.is_empty() {
            self.run("Restoring", move |_| files::restore_all(&paths), |window, outcome| {
                window.toast(&format!("Restored {}", many(outcome.done)));
            });
        }
    }

    pub(crate) fn duplicate_chosen(&self) {
        let paths = self.chosen_paths();
        if paths.is_empty() || self.place() == Place::Trash {
            return;
        }
        self.run(
            "Duplicating",
            move |work| files::duplicate_all(&paths, work),
            |window, outcome| {
                let made: Vec<PathBuf> = window
                    .undo
                    .borrow()
                    .iter()
                    .filter_map(|step| if let Undo::Made(p) = step { Some(p.clone()) } else { None })
                    .collect();
                window.find.replace(made);
                window.told(&format!("Duplicated {}", many(outcome.done)));
            },
        );
    }

    pub(crate) fn link_chosen(&self) {
        let Place::Folder(folder) = self.place() else { return };
        let paths = self.chosen_paths();
        if paths.is_empty() {
            return;
        }
        self.run(
            "Creating links",
            move |_| files::link_all(&paths, &folder),
            |window, outcome| {
                let made: Vec<PathBuf> = window
                    .undo
                    .borrow()
                    .iter()
                    .filter_map(|step| if let Undo::Made(p) = step { Some(p.clone()) } else { None })
                    .collect();
                window.find.replace(made);
                window.told(&format!("Created {}", many(outcome.done)));
            },
        );
    }

    pub(crate) fn copy_chosen_paths(&self) {
        let paths = self.chosen_paths();
        let text = if paths.is_empty() {
            match self.place() {
                Place::Folder(folder) | Place::Found(folder, ..) => folder.to_string_lossy().into_owned(),
                _ => return,
            }
        } else {
            paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n")
        };
        gtk_app::copy(&text);
        self.toast("Copied path to clipboard");
    }

    pub(crate) fn compress_paths(&self, paths: Vec<PathBuf>, folder: PathBuf, name: String, kind: ArchiveKind) {
        self.run(
            "Compressing",
            move |work| files::compress_archive(&paths, &folder, &name, kind, work),
            |window, _| {
                let made: Vec<PathBuf> = window
                    .undo
                    .borrow()
                    .iter()
                    .filter_map(|step| if let Undo::Made(p) = step { Some(p.clone()) } else { None })
                    .collect();
                window.find.replace(made);
                window.told("Archive created");
            },
        );
    }

    pub(crate) fn extract_file(&self, archive: &Path) {
        if self.place() == Place::Trash {
            return;
        }
        let target_folder = match self.place() {
            Place::Folder(folder) => folder,
            _ => archive.parent().map_or_else(|| home(""), Path::to_path_buf),
        };
        let archive = archive.to_path_buf();
        self.run(
            "Extracting",
            move |work| files::extract_archive(&archive, &target_folder, work),
            |window, _| {
                let made: Vec<PathBuf> = window
                    .undo
                    .borrow()
                    .iter()
                    .filter_map(|step| if let Undo::Made(p) = step { Some(p.clone()) } else { None })
                    .collect();
                window.find.replace(made);
                window.told("Extracted archive");
            },
        );
    }

    pub(crate) fn set_wallpaper(&self, picture: &Path) {
        let path_str = picture.to_string_lossy().into_owned();
        self.toast("Setting desktop background…");
        self.work(
            move || ashlar_native::output(20, &["/usr/local/bin/ashlar-theme", "wallpaper", &path_str]).0,
            |window, worked| {
                window.toast(if worked {
                    "Desktop background updated."
                } else {
                    "Could not set this picture as the background."
                });
            },
        );
    }

    pub(crate) fn open_terminal_at(&self, folder: &Path) {
        let cmd = format!("cd {} && exec /usr/local/bin/xdg-terminal-exec", quote_word(&folder.to_string_lossy()));
        ashlar_native::spawn_shell(&cmd);
    }

    pub(crate) fn take(&self, cut: bool) {
        let paths = self.chosen_paths();
        if paths.is_empty() || self.place() == Place::Trash {
            return;
        }
        let addresses: String = paths.iter().map(|path| files::address(path) + "\r\n").collect();
        let names = paths.iter().map(|path| path.to_string_lossy()).collect::<Vec<_>>().join("\n");
        self.clipboard.hold(&[
            (files::CLIPBOARD, &files::clipboard_text(&paths, cut)),
            ("text/uri-list", &addresses),
            ("text/plain;charset=utf-8", &names),
        ]);
        self.show_pale(if cut { paths.iter().cloned().collect() } else { HashSet::new() });
        self.toast(&format!(
            "{} {}. Paste where you want {}.",
            if cut { "Cut" } else { "Copied" },
            many(paths.len()),
            if paths.len() == 1 { "it" } else { "them" }
        ));
        if self.select_mode.get() {
            self.set_select_mode(false);
        }
        self.clear_selection();
        self.show_choice();
    }

    fn show_pale(&self, pale: HashSet<PathBuf>) {
        self.looks.borrow().values().for_each(|look| look.whole.set_class("cut", pale.contains(&look.path)));
        self.pale.replace(pale);
    }

    fn read_cut(&self) {
        if !self.clipboard.holds(files::CLIPBOARD) && !self.pale.borrow().is_empty() {
            self.show_pale(HashSet::new());
        }
    }

    pub(crate) fn paste(&self) {
        let Place::Folder(folder) = self.place() else { return };
        if !self.can_paste() || self.is_working() {
            return;
        }
        let has_native = self.clipboard.holds(files::CLIPBOARD);
        let read = move || {
            if has_native {
                let text = ashlar_native::output(5, &["wl-paste", "--no-newline", "--type", files::CLIPBOARD]).1;
                if let Some(parsed) = files::from_clipboard(&text) {
                    return Some(parsed);
                }
            }
            let uris = ashlar_native::output(5, &["wl-paste", "--no-newline", "--type", "text/uri-list"]).1;
            let paths = files::from_uri_list(&uris);
            (!paths.is_empty()).then_some((paths, false))
        };
        self.work(read, move |window, payload| {
            let Some((paths, cut)) = payload else { return };
            window.bring_with_clash_prompt(paths, folder, cut, true);
        });
    }

    fn drop_into_folder(&self, paths: Vec<PathBuf>, folder: PathBuf, copy: bool) {
        // A folder that is let go on itself was not meant to go anywhere.
        if paths.is_empty() || paths.contains(&folder) || self.is_working() {
            return;
        }
        // To another drive it is copied, as everywhere else, unless Shift is held.
        let drive = |path: &Path| path.symlink_metadata().ok().map(|about| about.dev());
        let to_other = paths.first().is_some_and(|path| drive(path) != drive(&folder));
        let copy = copy || (to_other && gtk::modifiers() & 1 == 0);
        // Dropping onto the exact same parent folder without `copy` is a no-op.
        if !copy && paths.iter().all(|p| p.parent() == Some(folder.as_path())) {
            return;
        }
        self.bring_with_clash_prompt(paths, folder, !copy, false);
    }

    fn bring_with_clash_prompt(&self, paths: Vec<PathBuf>, folder: PathBuf, moving: bool, from_clipboard: bool) {
        let clashes = files::clashes(&paths, &folder);
        let make_action = |clash: Clash| -> Box<dyn Fn(&Window)> {
            let (paths, folder) = (paths.clone(), folder.clone());
            Box::new(move |window| window.bring(paths.clone(), folder.clone(), moving, clash, from_clipboard))
        };
        let text = match &clashes[..] {
            [] => return make_action(Clash::KeepBoth)(self),
            [name] => format!("{name} is already in {}.", files::name_of(&folder)),
            several => format!("{} of these names are already in {}.", several.len(), files::name_of(&folder)),
        };
        let answers = vec![
            ("Keep both".to_string(), "suggested-action", make_action(Clash::KeepBoth)),
            ("Replace".into(), "ends", make_action(Clash::Replace)),
            ("Skip".into(), "skip", make_action(Clash::Skip)),
        ];
        self.question(&text, None, answers);
    }

    fn bring(&self, paths: Vec<PathBuf>, folder: PathBuf, moving: bool, clash: Clash, from_clipboard: bool) {
        let dest = folder.clone();
        let job = move |work: &Work| files::bring_all(&paths, &dest, moving, clash, work);
        self.run(if moving { "Moving" } else { "Copying" }, job, move |window, outcome| {
            if moving && from_clipboard {
                window.clipboard.hold(&[]);
                window.show_pale(HashSet::new());
            }
            let placed = |step: &Undo| match step {
                Undo::Moved(now, _) | Undo::Made(now) => Some(now.clone()),
                Undo::Trashed(_) => None,
            };
            if window.place() == Place::Folder(folder.clone()) {
                window.find.replace(window.undo.borrow().iter().filter_map(placed).collect());
            }
            window.told(&format!("{} {}", if moving { "Moved" } else { "Copied" }, many(outcome.done)));
        });
    }

    fn open_another(&self) {
        let folder = match self.place() {
            Place::Folder(folder) | Place::Found(folder, ..) => folder,
            _ => home(""),
        };
        ashlar_native::spawn(&["/usr/local/bin/ashlar-files", "--new", &folder.to_string_lossy()]);
    }

    fn asked(&self, words: &[String]) {
        match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["--search", query, ..] => {
                self.go_to(&home(""));
                self.search_bar.show(true);
                self.search_toggle.turn(true);
                self.search.type_in(query);
            }
            ["--show", path, ..] => {
                let path = Path::new(path);
                self.find.replace(vec![path.to_path_buf()]);
                self.go_to(path.parent().unwrap_or(path));
            }
            [path, ..] if !path.is_empty() => self.open(Path::new(path)),
            _ => {}
        }
    }

    fn open(&self, path: &Path) {
        if path.is_dir() {
            self.go_to(path);
        } else if let Some(folder) = path.parent().filter(|folder| folder.is_dir()) && path.exists() {
            self.find.replace(vec![path.to_path_buf()]);
            self.go_to(folder);
        } else {
            self.toast(&format!("{} was not found.", files::name_of(path)));
        }
    }
}

pub fn run(words: &[String], listener: Option<UnixListener>) {
    let files = Window::new();
    files.build();
    files.show_place(Place::Folder(home("")), false);
    files.asked(words);
    if let Some(first) = files.tabs.borrow_mut().first_mut() {
        first.before.clear();
        first.after.clear();
    }
    files.sync_nav_buttons();
    app::ends_with(&files.window);
    if let Some(listener) = listener {
        let shown = files.clone();
        app::when_asked(listener, move |words| {
            app::show(&shown.window);
            // When launched again with a folder while already open, open in a New Tab if different!
            if !words.is_empty() && words[0] != "--search" && words[0] != "--show" {
                let target = Path::new(&words[0]);
                if target.is_dir() && Place::Folder(target.to_path_buf()) != shown.place() {
                    shown.new_tab(Place::Folder(target.to_path_buf()), true);
                    app::bring_forward(ID);
                    return;
                }
            }
            shown.asked(&words);
            app::bring_forward(ID);
        });
    }
    files.window.present();
    files.focus_cells();
    gtk::run_main_loop();
}
