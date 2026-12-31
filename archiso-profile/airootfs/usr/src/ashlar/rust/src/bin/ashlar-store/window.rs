//! The window of the App Store: the search, the categories and the list of apps

use crate::app::{self, on_click};
use crate::cards::{Card, Job, State, press_effect};
use crate::details::{DetailView, MediaKind, Page};
use crate::gtk::{self, Line, Object, Screen, app as adw};
use crate::updates::UpdatesPage;
use ashlar_native::json::Json;
use ashlar_native::recipes;
use ashlar_native::store::{self, Action, CATEGORIES, Installed, Update};
use ashlar_native::store_details::{self, AppDetails};
use ashlar_native::{output, spawn};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Held by whoever changes packages: only one at a time can.
pub static PACKAGES: Mutex<()> = Mutex::new(());

/// So many cards are added at a time. All of them at once would take seconds and a lot of memory.
const SOME: usize = 30;

/// What other threads have to say
pub enum News {
    /// A job goes on: the app, and what is happening to it
    Doing(String, String),
    Done { item: Json, action: Action, error: Option<String>, installed: Installed },
    Found { words: String, items: Vec<Json>, installed: Installed },
    Updates(Vec<Update>, bool),
    Log(String),
    Updated { worked: bool, installed: Installed },
    Details { req_id: u64, details: AppDetails },
    Media { req_id: u64, kind: MediaKind, index: usize, path: PathBuf },
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Browse,
    Installed,
    Updates,
}

pub struct Store {
    me: Weak<Store>,
    window: Object,
    pub catalog: RefCell<Vec<Json>>,
    pub installed: RefCell<Installed>,
    category: Cell<&'static str>,
    pub tab: Cell<Tab>,
    search: Object,
    top_bar: Object,
    status: Object,
    bar: Object,
    count: Object,
    /// The list, and what is in it now
    list: Object,
    scroller: Object,
    pub shown: RefCell<Vec<Object>>,
    /// The apps that belong below those, in the opposite order
    more: RefCell<Vec<Json>>,
    /// The cards in the list, by the id of the app
    pub cards: RefCell<HashMap<String, Rc<Card>>>,
    /// What is happening to apps. Jobs run one after the other.
    pub jobs: RefCell<HashMap<String, Job>>,
    waiting: Sender<(Json, Action)>,
    pub busy: Cell<bool>,
    pub updates: UpdatesPage,
    pub detail: DetailView,
    pub stack: Object,
    pub browse_page: Object,
    file_btn: Object,
    back_btn: Object,
    pub tabs: [(Tab, Object); 3],
    categories: Vec<(&'static str, Object)>,
    pub news: Line<News>,
}

impl Screen for Store {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

/// Does the jobs, one after the other, for as long as the Store runs.
fn do_jobs(jobs: &Receiver<(Json, Action)>, news: &Line<News>) {
    for (item, action) in jobs {
        let _only_one = PACKAGES.lock();
        let id = item.text("id").to_string();
        let doing = |text: &str| news.send(News::Doing(id.clone(), text.to_string()));
        doing(if action == Action::Install { "Starting…" } else { "Removing…" });
        let error = store::work(&item, action, doing).err();
        store::sync_launchers(&store::catalog());
        news.send(News::Done { item, action, error, installed: Installed::read() });
    }
}

/// Something to read, in place of apps
pub fn banner(text: &str) -> Object {
    gtk::row(12).class("card").with(&gtk::label(text).left().wrapped().margins(14, 16, 14))
}

impl Store {
    pub fn open(installed: Installed, words: &[String]) -> Rc<Store> {
        let catalog = store::catalog();
        let window = adw::window("Ashlar App Store", 940, 660).size(360, 420);
        let receiver: Rc<RefCell<Weak<Store>>> = Rc::default();
        let to = receiver.clone();
        let news = gtk::line(move |news| {
            if let Some(store) = to.borrow().upgrade() {
                store.hear(news);
            }
            true
        });
        let news = news.expect("the Store cannot make a line between its threads");
        let (waiting, jobs) = channel();
        let tell = news.clone();
        std::thread::spawn(move || do_jobs(&jobs, &tell));

        let tab = |tab, text: &str| (tab, gtk::button(text));
        let list = gtk::column(8);
        let store = Rc::new_cyclic(|me| Store {
            me: me.clone(),
            window: window.clone(),
            installed: RefCell::new(installed),
            category: Cell::new(CATEGORIES[0]),
            tab: Cell::new(Tab::Browse),
            search: gtk::search_field("Filter 100+ popular apps or search Arch & Flathub online…").class("touch-search").hexpand(),
            top_bar: gtk::column(6).margins(10, 18, 4),
            status: gtk::label("").class("dim-label").left().wrapped(),
            bar: gtk::meter(),
            count: gtk::label("").class("dim-label").left(),
            scroller: gtk::scroller(&list, false).vexpand(),
            list,
            shown: RefCell::default(),
            more: RefCell::default(),
            cards: RefCell::default(),
            jobs: RefCell::default(),
            waiting,
            busy: Cell::new(false),
            updates: UpdatesPage::new(),
            detail: DetailView::new(),
            stack: gtk::stack(0).vexpand(),
            browse_page: gtk::column(10).margins(8, 18, 14),
            file_btn: gtk::button("📦 Install File…").tooltip("Install a downloaded .AppImage, .flatpakref, .pkg.tar.zst, or .tar.gz graphically"),
            back_btn: gtk::button("← Back").class("touch-act"),
            tabs: [
                tab(Tab::Browse, &format!("🛒 Store ({})", catalog.len())),
                tab(Tab::Installed, "✓ Installed"),
                tab(Tab::Updates, "⬇ Updates"),
            ],
            categories: CATEGORIES.iter().map(|name| (*name, press_effect(gtk::button(name).class("touch-pill")))).collect(),
            catalog: RefCell::new(catalog),
            news,
        });
        receiver.replace(Rc::downgrade(&store));
        store.build();
        store.asked(words, false);
        std::thread::spawn(|| {
            store::sync_launchers(&store::catalog());
            store_details::tidy_cache();
            if recipes::there_is("flatpak") {
                let _ = output(15, &["flatpak", "remote-add", "--if-not-exists", "--user", "flathub", recipes::FLATHUB]);
                let _ = output(20, &["/usr/local/bin/ashlar-theme", "flatpak"]);
            }
        });
        store
    }

    fn build(&self) {
        let file = self.file_btn.clone();
        self.on_click(&file, |store| {
            adw::pick_file(&store.window, "Select a downloaded app (.AppImage, .flatpakref, .pkg.tar.zst, .tar.gz)", |file| {
                spawn(&["/usr/local/bin/ashlar-pkg-install", &file.to_string_lossy()]);
            });
        });
        self.back_btn.show(false);
        self.on_click(&self.back_btn, Store::close_detail);
        let reload = gtk::button("↻ Reload").tooltip("Reload catalog (picks up apps added by AI agents)");
        self.on_click(&reload, Store::reload);
        let mut tabs = gtk::row(4).class("linked");
        for (tab, button) in &self.tabs {
            let tab = *tab;
            self.on_click(button, move |store| store.switch_to(tab));
            tabs = tabs.with(button);
        }
        let header = adw::header_bar(&tabs);
        header.at_start(&self.back_btn);
        header.at_start(&file);
        header.at_end(&reload);

        let online = gtk::button("🔍 Search Online").class("suggested-action").class("touch-act");
        self.on_click(&online, Store::search_online);
        self.search.on("search-changed", self.handler(|store, _| store.render()));
        self.search.on("activate", self.handler(|store, _| store.search_online()));
        let mut categories = gtk::row(6);
        for (name, button) in &self.categories {
            let name = *name;
            self.on_click(button, move |store| {
                store.category.set(name);
                store.render();
            });
            categories = categories.with(button);
        }
        let page = self.browse_page.clone();
        page.with(&gtk::row(8).with(&self.search).with(&online))
            .with(&gtk::row_scroller(&categories))
            .with(&self.count)
            .with(&self.scroller);
        self.scroller.on_scroll(self.handler(|store, _| {
            let (down, most) = store.scroller.scrolled();
            if most - down < 1200.0 {
                store.add_cards();
            }
        }));
        self.stack.add_page(&self.browse_page);
        self.stack.add_page(&self.updates.page);
        self.stack.add_page(&self.detail.page);
        self.stack.add_page(&self.detail.lightbox_page);
        let stack_host = gtk::overlay(&self.stack).vexpand();
        self.updates.connect(self);
        self.detail.connect(self, &stack_host);
        let keys = gtk::key_controller();
        let me_k = self.me.clone();
        keys.on("key-pressed", move |values| {
            let Some(store) = me_k.upgrade() else { return false };
            let showing = store.detail.showing.get();
            match values[1].uint() {
                0xff1b if showing != Page::Main => {
                    store.close_detail();
                    true
                }
                0xff51 if showing == Page::Lightbox => {
                    store.step_lightbox(-1);
                    true
                }
                0xff53 if showing == Page::Lightbox => {
                    store.step_lightbox(1);
                    true
                }
                _ => false,
            }
        });
        self.window.add_controller(keys);

        self.bar.show(false);
        let top = self.top_bar.clone().with(&self.bar).with(&self.status);
        self.status.set_text(&format!(
            "{} popular apps ready — tap Install to add one. It is pinned to Home when it's ready. AI agents can add more anytime.",
            self.catalog.borrow().len()
        ));
        let body = gtk::column(0).class("ashlar-body").vexpand().with(&top).with(&stack_host);
        self.window.set_content(&gtk::column(0).with(&header).with(&body));
        // Beside another window on the upright tablet there is only room for the most important words.
        let [(_, browse), (_, installed), (_, updates)] = &self.tabs;
        let short =
            [(&file, "📦"), (&reload, "↻"), (browse, "Store"), (installed, "Installed"), (updates, "Updates"), (&online, "🔍")];
        self.window.short_texts_while("max-width: 640sp", &short);
        app::ends_with(&self.window);
        self.window.fills_upright_screen();
    }

    /// Shows the window, with what the command line asks for.
    pub fn asked(&self, words: &[String], again: bool) {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        match words[..] {
            ["--install", id, ..] => {
                let found = self.catalog.borrow().iter().find(|item| item.text("id") == id).cloned();
                if let Some(item) = found {
                    self.category.set(CATEGORIES[0]);
                    self.search.type_in(item.text("name")); // so that its progress is on the screen
                    self.switch_to(Tab::Browse);
                    self.start_job(&item, Action::Install);
                }
            }
            ["--updates", ..] => self.switch_to(Tab::Updates),
            ["--category", wanted, ..] => {
                if let Some(name) = CATEGORIES.iter().find(|name| **name == wanted) {
                    self.category.set(name);
                    self.search.type_in("");
                    self.switch_to(Tab::Browse);
                }
            }
            ["--show", id, ..] => {
                let needle = id.to_lowercase();
                let found = self.catalog.borrow().iter().find(|item| {
                    item.text("id").eq_ignore_ascii_case(&needle)
                        || item.text("pkg").eq_ignore_ascii_case(&needle)
                        || item.text("name").eq_ignore_ascii_case(&needle)
                }).cloned();
                if let Some(item) = found {
                    self.open_detail(&item);
                }
            }
            _ => {}
        }
        if self.shown.borrow().is_empty() && self.tab.get() != Tab::Updates && self.detail.showing.get() == Page::Main {
            self.switch_to(Tab::Browse);
        }
        // GTK would choose the search, and the on-screen keyboard would hide half of the apps before anyone types.
        self.tabs[0].1.focus();
        app::show(&self.window);
        if again {
            app::bring_forward(crate::ID);
        }
    }

    pub fn set_header_for(&self, page: Page) {
        let in_detail = page != Page::Main;
        self.back_btn.show(in_detail);
        self.file_btn.show(!in_detail);
        self.top_bar.show(!in_detail);
        self.back_btn.set_button_text(if page == Page::Lightbox { "← App" } else { "← Back" });
    }

    pub fn switch_to(&self, tab: Tab) {
        self.leave_detail();
        self.tab.set(tab);
        for (other, button) in &self.tabs {
            button.set_class("suggested-action", *other == tab);
        }
        if tab == Tab::Updates {
            self.stack.show_page(&self.updates.page);
        } else {
            self.stack.show_page(&self.browse_page);
            self.render();
        }
    }

    fn reload(&self) {
        self.catalog.replace(store::catalog());
        let count = self.catalog.borrow().len();
        self.render();
        self.say(&format!("Reloaded catalog: {count} apps loaded from ~/.config/ashlar/store-catalog.json."));
        self.work(Installed::read, |store, installed| {
            store.installed.replace(installed);
            store.render();
        });
    }

    pub fn say(&self, text: &str) {
        self.status.set_text(text);
    }

    /// Whether something runs that has nothing to do with a card
    pub fn set_busy(&self, busy: bool, says: &str) {
        self.say(says);
        self.busy.set(busy);
        self.bar.show(busy);
        if busy {
            let (me, bar) = (self.me.clone(), self.bar.clone());
            gtk::every(120, move || {
                bar.pulse();
                me.upgrade().is_some_and(|store| store.busy.get())
            });
        }
        self.tell_whether_working();
    }

    /// Closing the window must not stop an install or an update halfway.
    pub fn tell_whether_working(&self) {
        let working = self.jobs.borrow().values().any(|job| matches!(job.state, State::Waiting | State::Running));
        app::set_busy(working || self.busy.get());
    }

    // ---- The list

    fn put(&self, items: Vec<Object>) {
        for old in self.shown.take() {
            self.list.take_out(&old);
        }
        self.more.take();
        self.cards.take();
        self.scroller.scroll_to_top();
        for item in &items {
            self.list.clone().with(item);
        }
        self.shown.replace(items);
    }

    /// Shows these apps: the first ones now, and the others when they are scrolled to.
    fn put_cards(&self, items: Vec<Json>) {
        self.put(Vec::new());
        self.more.replace(items.into_iter().rev().collect());
        self.add_cards();
    }

    fn add_cards(&self) {
        let mut more = self.more.borrow_mut();
        let next = more.len().saturating_sub(SOME);
        let items = more.split_off(next);
        drop(more);
        for item in items.iter().rev() {
            let card = Card::new(self, item, self.installed.borrow().has(item));
            self.list.clone().with(&card.widget);
            self.shown.borrow_mut().push(card.widget.clone());
            self.cards.borrow_mut().insert(item.text("id").to_string(), card);
            self.show_actions(item.text("id"));
        }
    }

    /// Shows the apps of the catalog that belong to the category and the typed words.
    pub fn render(&self) {
        let (category, wanted) = (self.category.get(), self.search.typed().trim().to_lowercase());
        for (name, button) in &self.categories {
            button.set_class("suggested-action", *name == category);
        }
        let only_installed = self.tab.get() == Tab::Installed;
        let fits = |item: &&Json| {
            let words = || ["name", "desc", "category", "pkg"].map(|key| item.text(key).to_lowercase()).join(" ");
            (category == CATEGORIES[0] || item.text("category") == category)
                && (wanted.is_empty() || words().contains(&wanted))
                && (!only_installed || self.installed.borrow().has(item))
        };
        let catalog = self.catalog.borrow();
        let items: Vec<Json> = catalog.iter().filter(fits).cloned().collect();
        let mut says = match only_installed {
            true => "Installed catalog apps".to_string(),
            false => format!("Showing {} of {} curated popular apps", items.len(), catalog.len()),
        };
        drop(catalog);
        if category != CATEGORIES[0] {
            says += &format!(" in {category}");
        }
        self.count.set_text(&says);
        if !items.is_empty() {
            self.put_cards(items);
        } else {
            self.put(vec![banner(match only_installed {
                true => "No apps from this category are installed yet — switch to Store to install with one tap.",
                false => "No matching apps in the local catalog. Tap 'Search Online' to query Arch & Flathub.",
            })]);
        }
    }

    fn search_online(&self) {
        let words = self.search.typed().trim().to_string();
        if words.is_empty() {
            return self.render();
        }
        if self.busy.get() {
            return;
        }
        self.set_busy(true, &format!("Searching Arch & Flathub online for '{words}'…"));
        let news = self.news.clone();
        std::thread::spawn(move || {
            let items = {
                let _only_one = PACKAGES.lock(); // it brings the package lists up to date
                store::search_online(&words)
            };
            news.send(News::Found { words, items, installed: Installed::read() });
        });
    }

    // ---- Jobs

    pub fn start_job(&self, item: &Json, action: Action) {
        let id = item.text("id");
        if self.jobs.borrow().get(id).is_some_and(|job| job.state != State::Failed) {
            return;
        }
        self.set_job(id, State::Waiting, "Waiting…");
        let _ = self.waiting.send((item.clone(), action));
    }

    pub fn set_job(&self, id: &str, state: State, text: &str) {
        self.jobs.borrow_mut().insert(id.to_string(), Job { state, text: text.to_string() });
        self.show_actions(id);
        self.tell_whether_working();
    }

    /// The job is over, and the buttons come back.
    pub fn end_job(&self, id: &str) {
        self.jobs.borrow_mut().remove(id);
        self.show_actions(id);
    }

    /// Shows for a moment that something worked.
    pub fn show_done(&self, id: &str, text: &str) {
        self.set_job(id, State::Done, text);
        let id = id.to_string();
        self.later(1500, move |store| {
            if store.jobs.borrow().get(&id).is_some_and(|job| job.state == State::Done) {
                store.end_job(&id);
                if store.tab.get() == Tab::Installed {
                    store.render();
                }
            }
        });
    }

    fn hear(&self, news: News) {
        match news {
            News::Doing(id, text) => self.set_job(&id, State::Running, &text),
            News::Done { item, action, error, installed } => {
                self.installed.replace(installed);
                let id = item.text("id");
                if let Some(card) = self.cards.borrow().get(id) {
                    card.installed.set(self.installed.borrow().has(&item));
                }
                let installs = action == Action::Install;
                match error {
                    Some(error) => {
                        let what = if installs { "install" } else { "remove" };
                        self.set_job(id, State::Failed, &format!("Could not {what} it. {error}"));
                    }
                    None => {
                        if installs {
                            store::pin(&item);
                        } else {
                            store::unpin(&item);
                        }
                        self.show_done(id, if installs { "✓ Installed" } else { "✓ Removed" });
                    }
                }
            }
            News::Found { words, items, installed } => {
                self.installed.replace(installed);
                self.count.set_text("Online results");
                self.set_busy(false, &format!("Found {} online results for '{words}'.", items.len()));
                if items.is_empty() {
                    self.put(vec![banner(&format!("No online results for '{words}'. Try another keyword or tap 'Install File…'."))]);
                } else {
                    self.put_cards(items);
                }
            }
            News::Updates(found, worked) => self.show_updates(&found, worked),
            News::Log(line) => self.updates.log(&line),
            News::Updated { worked, installed } => {
                self.installed.replace(installed);
                self.updates_done(worked);
                self.refresh_detail_actions();
            }
            News::Details { req_id, details } => self.receive_details(req_id, details),
            News::Media { req_id, kind, index, path } => self.receive_media(req_id, kind, index, &path),
        }
    }
}

pub fn act_button(text: &str, call: impl Fn() + 'static) -> Object {
    on_click(gtk::button(text).class("touch-act"), call)
}
