//! The page with updates: what there is, and "Update All"

use crate::gtk::{self, Object, Screen, app as adw};
use crate::update_list;
use crate::window::{News, PACKAGES, Store, Tab, act_button, banner};
use ashlar_native::each_line;
use ashlar_native::store::{self, Installed};
use ashlar_native::updates::{self, Found};
use std::cell::RefCell;
use std::thread;

pub struct UpdatesPage {
    pub page: Object,
    list: Object,
    shown: RefCell<Vec<Object>>,
    log: Object,
}

impl UpdatesPage {
    pub fn new() -> UpdatesPage {
        let page = UpdatesPage {
            page: gtk::column(12).margins(10, 18, 16),
            list: gtk::column(8),
            shown: RefCell::default(),
            log: gtk::text_view().as_log(),
        };
        page.put(vec![banner("Tap 'Check for Updates' to see what is new, or 'Update All' to update everything at once.")]);
        page.log("Ready.");
        page
    }

    /// Puts everything in its place.
    pub fn connect(&self, store: &Store) {
        let words = gtk::column(2).hexpand().size(300, -1);
        let words = words.with(&gtk::label("Updates").class("title-2").left().wrapped()).with(
            &gtk::label("AshlarOS, the system and all your apps")
                .class("dim-label")
                .left()
                .wrapped(),
        );
        let does = |call: fn(&Store)| {
            let store = store.me().clone();
            move || {
                if let Some(store) = store.upgrade() {
                    call(&store);
                }
            }
        };
        let check = act_button("🔍 Check for Updates", does(Store::check_updates));
        let all = act_button("⬇ Update All", does(Store::update_all)).class("suggested-action");
        let page = self.page.clone();
        page.with(&adw::wrapping_row(10).wrap(&words).wrap(&check).wrap(&all))
            .with(&gtk::scroller(&self.list, false).vexpand())
            .with(&gtk::label("Technical Details").class("heading").left())
            .with(&gtk::scroller(&self.log, false).at_least(130));
    }

    pub fn log(&self, line: &str) {
        self.log.add_line(line, line.starts_with('✓'));
    }

    fn put(&self, items: Vec<Object>) {
        for old in self.shown.take() {
            self.list.take_out(&old);
        }
        for item in &items {
            self.list.clone().with(item);
        }
        self.shown.replace(items);
    }
}

impl Store {
    fn check_updates(&self) {
        if self.busy.get() {
            return;
        }
        self.set_busy(true, "Looking for updates…");
        self.updates.log("→ Looking for updates of AshlarOS, apps and the system…");
        let news = self.news.clone();
        thread::spawn(move || {
            news.send(News::Updates(updates::look()));
        });
    }

    pub fn show_updates(&self, found: &Found) {
        let page = &self.updates;
        let summary = found.summary();
        if found.is_empty() && found.failed {
            page.put(vec![banner("Could not look for updates. Check the Wi-Fi, then try again.")]);
            page.log("✗ Update check failed.");
            return self.set_busy(false, "Update check failed.");
        }
        page.put(vec![if found.is_empty() { banner("✓ Everything is up to date.") } else { update_list::list(found) }]);
        page.log(&summary);
        self.set_busy(false, &summary);
    }

    fn update_all(&self) {
        if self.busy.get() {
            return;
        }
        self.switch_to(Tab::Updates);
        self.set_busy(true, "Updating Ashlar OS, Arch packages, Flatpak apps, Brave & Games…");
        self.updates.log("→ Starting full graphical update (Ashlar OS + Arch + Flatpak + Brave + Games)…");
        let news = self.news.clone();
        thread::spawn(move || {
            let log = |line: &str| news.send(News::Log(line.to_string()));
            let mut worked = true;
            for (name, words) in store::update_steps() {
                log(&format!("==> Running {name}…"));
                let _only_one = PACKAGES.lock();
                match each_line(words, log) {
                    Ok(code) => worked &= code == Some(0),
                    Err(error) => {
                        worked = false;
                        log(&format!("[warn] {name}: {error}"));
                    }
                }
            }
            news.send(News::Updated { worked, installed: Installed::read() });
        });
    }

    pub fn updates_done(&self, worked: bool) {
        let says = if worked { "All OS & App Store updates applied!" } else { "Update finished with warnings — see log below." };
        self.updates.log(&format!("{} {says}", if worked { "✓" } else { "✗" }));
        self.set_busy(false, says);
    }
}
