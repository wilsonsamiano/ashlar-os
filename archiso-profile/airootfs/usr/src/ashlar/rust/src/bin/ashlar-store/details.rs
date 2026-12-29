//! Full-spread app detail page and screenshot lightbox for the App Store.

use crate::app::on_click;
use crate::cards::{self, State};
use crate::gtk::{self, Align, Fit, Object, Screen, app as adw};
use crate::window::{News, Store};
use ashlar_native::json::Json;
use ashlar_native::spawn;
use ashlar_native::store::{self, Action};
use ashlar_native::store_details::{self, AppDetails, LightboxSwipe, VideoReview, WrittenReview};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq)]
pub enum MediaKind {
    ShotThumb,
    ShotFull,
    YtThumb,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Main,
    Detail,
    Lightbox,
}

pub struct DetailView {
    pub page: Object,
    scroller: Object,
    body: Object,
    pub lightbox_page: Object,
    lightbox_pic: Object,
    lightbox_caption: Object,
    lightbox_index: Cell<usize>,
    lightbox_prev: Object,
    lightbox_next: Object,
    pub showing: Cell<Page>,
    back_layer: Object,
    back_arrow: Object,
    back_start_y: Cell<f64>,
    back_active: Cell<bool>,
    back_last: Cell<(f64, f64, f64)>,
    back_anim: Cell<u64>,
    pub item: RefCell<Option<Json>>,
    pub req_id: Cell<u64>,
    actions_slot: RefCell<Option<Object>>,
    /// What the place of the buttons shows now, and the text that changes while a job goes on
    actions_now: RefCell<Option<Object>>,
    actions_state: Cell<Option<State>>,
    actions_doing: RefCell<Option<Object>>,
    shot_pics: RefCell<Vec<Object>>,
    shot_urls: RefCell<Vec<(String, String, String)>>,
    yt_pics: RefCell<Vec<Object>>,
    children: RefCell<Vec<Object>>,
}

impl DetailView {
    pub fn new() -> DetailView {
        let body = gtk::column(16).margins(12, 18, 28);
        let scroller = gtk::scroller(&body, false).vexpand();
        let page = gtk::column(0).vexpand().with(&scroller);

        let lightbox_pic = gtk::picture_empty(Fit::Contain).hexpand().vexpand();
        let lightbox_caption = gtk::label("").class("dim-label").wrapped().lines_centered().centered();
        let lightbox_prev = gtk::button("‹ Prev").class("touch-act");
        let lightbox_next = gtk::button("Next ›").class("touch-act");
        let nav = gtk::row(12).centered().with(&lightbox_prev).with(&lightbox_caption.clone().hexpand()).with(&lightbox_next);
        let lightbox_page = gtk::column(12).margins(12, 18, 18).vexpand().with(&lightbox_pic).with(&nav);

        let back_layer = gtk::fixed().hexpand().vexpand().clipped().pass_through();
        let size = store_details::BACK_ARROW_SIZE as i32;
        let back_arrow = gtk::label("←").class("back-edge-arrow").size(size, size).centered().pass_through();
        back_layer.put(&back_arrow, 0, 0);
        back_arrow.set_shown(false);

        DetailView {
            page,
            scroller,
            body,
            lightbox_page,
            lightbox_pic,
            lightbox_caption,
            lightbox_index: Cell::new(0),
            lightbox_prev,
            lightbox_next,
            showing: Cell::new(Page::Main),
            back_layer,
            back_arrow,
            back_start_y: Cell::new(0.0),
            back_active: Cell::new(false),
            back_last: Cell::new((-store_details::BACK_ARROW_SIZE, 0.0, 0.0)),
            back_anim: Cell::new(0),
            item: RefCell::new(None),
            req_id: Cell::new(0),
            actions_slot: RefCell::new(None),
            actions_now: RefCell::default(),
            actions_state: Cell::default(),
            actions_doing: RefCell::default(),
            shot_pics: RefCell::default(),
            shot_urls: RefCell::default(),
            yt_pics: RefCell::default(),
            children: RefCell::default(),
        }
    }

    pub fn connect(&self, store: &Store, stack_host: &Object) {
        stack_host.add_overlay(&self.back_layer);
        store.on_click(&self.lightbox_prev, |store| store.step_lightbox(-1));
        store.on_click(&self.lightbox_next, |store| store.step_lightbox(1));

        // Browser-style floating ← arrow pulled out by a single-finger swipe from the left edge.
        let back_swipe = gtk::first(gtk::drag_gesture());
        back_swipe.on(
            "drag-begin",
            store.handler(|store, values| {
                let (sx, sy) = (values[1].double(), values[2].double());
                if store.detail.showing.get() == Page::Main || !store_details::back_edge_start(sx) {
                    values[0].object().leave();
                    return;
                }
                let view = &store.detail;
                view.back_anim.set(view.back_anim.get().wrapping_add(1));
                view.back_start_y.set(sy);
                view.back_active.set(true);
                view.back_last.set((-store_details::BACK_ARROW_SIZE, sy, 0.0));
            }),
        );
        back_swipe.on(
            "drag-update",
            store.handler(|store, values| {
                let view = &store.detail;
                if !view.back_active.get() {
                    return;
                }
                let (dx, dy) = (values[1].double(), values[2].double());
                if store_details::should_claim_back_edge(dx, dy) {
                    values[0].object().claim();
                }
                let h = f64::from(view.back_layer.height());
                if let Some(pose) = store_details::back_arrow_pose(view.back_start_y.get(), dx, dy, h) {
                    view.back_last.set((pose.x, pose.y, pose.opacity));
                    view.back_layer.place(&view.back_arrow, pose.x, pose.y, 1.0, 1.0);
                    view.back_arrow.set_opacity(pose.opacity);
                    view.back_arrow.set_class("ready", pose.ready);
                    view.back_arrow.set_shown(true);
                } else {
                    view.back_arrow.set_shown(false);
                }
            }),
        );
        back_swipe.on(
            "drag-end",
            store.handler(|store, values| {
                if !store.detail.back_active.get() {
                    return;
                }
                let (dx, dy) = (values[1].double(), values[2].double());
                if store.detail.showing.get() != Page::Main && store_details::back_edge_commit(dx, dy) {
                    store.detail.hide_back_arrow();
                    store.close_detail();
                } else {
                    store.retract_back_arrow();
                }
            }),
        );
        back_swipe.on("cancel", store.handler(|store, _| store.retract_back_arrow()));
        stack_host.add_controller(back_swipe);

        // Single-finger swipe left/right steps through screenshots; swipe down closes.
        let pic_swipe = gtk::first(gtk::drag_gesture());
        pic_swipe.on(
            "drag-begin",
            store.handler(|store, values| {
                let (sx, sy) = (values[1].double(), values[2].double());
                if store.detail.lightbox_page.has_button_at(sx, sy) || store_details::back_edge_start(sx) {
                    values[0].object().leave();
                }
            }),
        );
        pic_swipe.on(
            "drag-update",
            store.handler(|_, values| {
                if store_details::should_claim_lightbox_swipe(values[1].double(), values[2].double()) {
                    values[0].object().claim();
                }
            }),
        );
        pic_swipe.on(
            "drag-end",
            store.handler(|store, values| {
                if store.detail.showing.get() != Page::Lightbox {
                    return;
                }
                let len = store.detail.shot_urls.borrow().len();
                match store_details::lightbox_swipe(values[1].double(), values[2].double(), len) {
                    Some(LightboxSwipe::Next) => store.step_lightbox(1),
                    Some(LightboxSwipe::Prev) => store.step_lightbox(-1),
                    Some(LightboxSwipe::Close) => store.close_detail(),
                    None => {}
                }
            }),
        );
        self.lightbox_page.add_controller(pic_swipe);
    }

    fn hide_back_arrow(&self) {
        self.back_anim.set(self.back_anim.get().wrapping_add(1));
        self.back_active.set(false);
        self.back_arrow.set_class("ready", false);
        self.back_arrow.set_shown(false);
    }

    fn clear_body(&self) {
        for old in self.children.take() {
            self.body.take_out(&old);
        }
        self.actions_slot.take();
        self.actions_now.take();
        self.actions_state.take();
        self.actions_doing.take();
        self.shot_pics.take();
        self.yt_pics.take();
    }

    fn push(&self, widget: &Object) {
        self.body.clone().with(widget);
        self.children.borrow_mut().push(widget.clone());
    }
}

fn backend_label(item: &Json) -> &'static str {
    match store::backend(item) {
        "flatpak" => "Flathub",
        "ai" => "Official",
        "web" => "By Wilson",
        "builtin" => "AshlarOS",
        _ => "Arch Linux",
    }
}

/// The addresses come from the internet, and the browser would also take files and options.
fn open_url(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://") {
        spawn(&["/usr/local/bin/ashlar-browser", url]);
    }
}

impl Store {
    fn retract_back_arrow(&self) {
        let view = &self.detail;
        if !view.back_active.replace(false) {
            return;
        }
        view.back_arrow.set_class("ready", false);
        let (start_x, y, start_op) = view.back_last.get();
        if start_x <= -store_details::BACK_ARROW_SIZE || start_op <= 0.01 {
            view.back_arrow.set_shown(false);
            return;
        }
        let anim_id = view.back_anim.get().wrapping_add(1);
        view.back_anim.set(anim_id);
        let started = Instant::now();
        let me = self.me().clone();
        view.back_layer.on_frame(move || {
            let Some(store) = me.upgrade() else { return false };
            let view = &store.detail;
            if view.back_anim.get() != anim_id {
                return false;
            }
            let t = (started.elapsed().as_secs_f64() / 0.11).clamp(0.0, 1.0);
            if t >= 1.0 {
                view.back_arrow.set_shown(false);
                return false;
            }
            let ease = 1.0 - (1.0 - t).powi(3);
            let x = start_x + (-store_details::BACK_ARROW_SIZE - start_x) * ease;
            let op = start_op * (1.0 - ease);
            view.back_layer.place(&view.back_arrow, x, y, 1.0, 1.0);
            view.back_arrow.set_opacity(op);
            true
        });
    }

    pub fn open_detail(&self, item: &Json) {
        let req_id = self.detail.req_id.get().wrapping_add(1);
        self.detail.req_id.set(req_id);
        self.detail.hide_back_arrow();
        self.detail.item.replace(Some(item.clone()));
        self.detail.shot_urls.take();
        self.detail.showing.set(Page::Detail);
        self.detail.scroller.scroll_to_top();
        self.set_header_for(Page::Detail);
        self.stack.show_page(&self.detail.page);

        self.render_detail(&store_details::first_details(item), true);

        let item_bg = item.clone();
        let news = self.news.clone();
        std::thread::spawn(move || {
            let details = store_details::fetch_details(&item_bg);
            news.send(News::Details { req_id, details });
        });
    }

    pub fn close_detail(&self) {
        self.detail.hide_back_arrow();
        if self.detail.showing.get() == Page::Lightbox {
            self.detail.showing.set(Page::Detail);
            self.set_header_for(Page::Detail);
            self.stack.show_page(&self.detail.page);
            return;
        }
        if self.shown.borrow().is_empty() {
            return self.switch_to(self.tab.get());
        }
        // The list stays where it was, with what was searched for.
        self.leave_detail();
        self.stack.show_page(&self.browse_page);
    }

    /// Nothing that is still on its way is shown any more, and the pictures give their memory back.
    pub fn leave_detail(&self) {
        self.detail.hide_back_arrow();
        self.set_header_for(Page::Main);
        if self.detail.showing.replace(Page::Main) == Page::Main {
            return;
        }
        self.detail.req_id.set(self.detail.req_id.get().wrapping_add(1));
        self.detail.item.take();
        // Otherwise the search takes the focus from the page, and the on-screen keyboard opens.
        self.tabs[0].1.focus();
        self.later(300, |store| {
            if store.detail.showing.get() == Page::Main {
                store.detail.clear_body();
                store.detail.lightbox_pic.no_picture();
            }
        });
    }

    pub fn receive_details(&self, req_id: u64, details: AppDetails) {
        if req_id != self.detail.req_id.get() {
            return;
        }
        self.render_detail(&details, false);

        // Download screenshots and YouTube thumbnails in background threads
        let news = self.news.clone();
        for (i, shot) in details.screenshots.iter().enumerate() {
            let url = shot.thumb_url.clone();
            let news = news.clone();
            std::thread::spawn(move || {
                if let Some(path) = store_details::download_media(&url) {
                    news.send(News::Media { req_id, kind: MediaKind::ShotThumb, index: i, path });
                }
            });
        }
        for (i, vid) in details.videos.iter().enumerate() {
            let url = vid.thumb_url.clone();
            let news = news.clone();
            std::thread::spawn(move || {
                if let Some(path) = store_details::download_media(&url) {
                    news.send(News::Media { req_id, kind: MediaKind::YtThumb, index: i, path });
                }
            });
        }
    }

    pub fn receive_media(&self, req_id: u64, kind: MediaKind, index: usize, path: &Path) {
        if req_id != self.detail.req_id.get() {
            return;
        }
        let Some(texture) = gtk::texture_from_file(path) else { return };
        match kind {
            MediaKind::ShotThumb => {
                if let Some(pic) = self.detail.shot_pics.borrow().get(index) {
                    pic.set_picture(&texture);
                }
            }
            MediaKind::ShotFull => {
                if self.detail.showing.get() == Page::Lightbox && self.detail.lightbox_index.get() == index {
                    self.detail.lightbox_pic.set_picture(&texture);
                }
            }
            MediaKind::YtThumb => {
                if let Some(pic) = self.detail.yt_pics.borrow().get(index) {
                    pic.set_picture(&texture);
                }
            }
        }
    }

    fn open_lightbox(&self, index: usize) {
        let len = self.detail.shot_urls.borrow().len();
        if index >= len {
            return;
        }
        self.detail.lightbox_index.set(index);
        self.detail.showing.set(Page::Lightbox);
        self.set_header_for(Page::Lightbox);
        self.stack.show_page(&self.detail.lightbox_page);
        self.load_lightbox_index(index);
    }

    pub fn step_lightbox(&self, delta: isize) {
        let len = self.detail.shot_urls.borrow().len();
        if len <= 1 {
            return;
        }
        let cur = self.detail.lightbox_index.get() as isize;
        let next = (cur + delta).rem_euclid(len as isize) as usize;
        self.detail.lightbox_index.set(next);
        self.load_lightbox_index(next);
    }

    fn load_lightbox_index(&self, index: usize) {
        let urls = self.detail.shot_urls.borrow();
        let len = urls.len();
        let Some((thumb, full, caption)) = urls.get(index).cloned() else { return };
        let next_full = (len > 1).then(|| urls[(index + 1) % len].1.clone());
        drop(urls);
        let label = if caption.is_empty() {
            format!("Screenshot {} of {len}", index + 1)
        } else {
            format!("{}  ({}/{len})", caption, index + 1)
        };
        self.detail.lightbox_caption.set_text(&label);
        self.detail.lightbox_prev.enable(len > 1);
        self.detail.lightbox_next.enable(len > 1);

        let full_loaded = store_details::cached_media(&full)
            .and_then(|path| gtk::texture_from_file(&path))
            .map(|tex| self.detail.lightbox_pic.set_picture(&tex))
            .is_some();
        if !full_loaded {
            let req_id = self.detail.req_id.get();
            let news = self.news.clone();
            if let Some(tex) = store_details::cached_media(&thumb).and_then(|path| gtk::texture_from_file(&path)) {
                self.detail.lightbox_pic.set_picture(&tex);
                std::thread::spawn(move || {
                    if let Some(path) = store_details::download_media(&full).or_else(|| store_details::download_media(&thumb)) {
                        news.send(News::Media { req_id, kind: MediaKind::ShotFull, index, path });
                    }
                });
            } else {
                // The small one is there already, and the sharp one follows.
                self.detail.lightbox_pic.no_picture();
                std::thread::spawn(move || {
                    for url in [thumb, full] {
                        if let Some(path) = store_details::download_media(&url) {
                            news.send(News::Media { req_id, kind: MediaKind::ShotFull, index, path });
                        }
                    }
                });
            }
        }

        if let Some(next_url) = next_full
            && store_details::cached_media(&next_url).is_none()
        {
            std::thread::spawn(move || {
                let _ = store_details::download_media(&next_url);
            });
        }
    }

    /// Fills the place of the buttons: the buttons, or what is happening to the app.
    pub fn refresh_detail_actions(&self) {
        let view = &self.detail;
        let Some(item) = view.item.borrow().clone() else { return };
        let Some(slot) = view.actions_slot.borrow().clone() else { return };
        let item = &item;
        let job = self.jobs.borrow().get(item.text("id")).cloned();
        let state = job.as_ref().map(|job| job.state);
        let text = job.map(|job| job.text).unwrap_or_default();
        if matches!(state, Some(State::Waiting | State::Running))
            && view.actions_state.get() == state
            && let Some(doing) = &*view.actions_doing.borrow()
        {
            return doing.set_text(&text); // The bar keeps moving smoothly.
        }
        view.actions_state.set(state);
        view.actions_doing.take();
        let failed = state == Some(State::Failed);
        let install: fn(&Store, &Json) = |store, item| store.start_job(item, Action::Install);

        let turn = match state {
            Some(State::Waiting | State::Running) => {
                let doing = gtk::label(&text).class("store-job-label");
                let bar = gtk::row(0).class("store-bar");
                bar.set_class("running", state == Some(State::Running));
                view.actions_doing.replace(Some(doing.clone()));
                gtk::column(6).class("store-job").with(&doing).with(&bar)
            }
            Some(State::Done) => gtk::row(8).with(&gtk::label(&text).class("store-done")),
            _ if self.installed.borrow().has(item) => adw::wrapping_row(8)
                .wrap(&self.button("Launch", "suggested-action", item, |_, item| cards::launch(item)))
                .wrap(&self.button("Pin to Home", "", item, |store, item| {
                    store::pin(item);
                    store.show_done(item.text("id"), "✓ On Home");
                }))
                .wrap(&self.button("Remove", "destructive-action", item, |store, item| store.start_job(item, Action::Remove))),
            _ => adw::wrapping_row(8).wrap(&self.button(if failed { "Try again" } else { "Install" }, "suggested-action", item, install)),
        };
        let turn = match failed {
            true => gtk::column(6).with(&turn).with(&gtk::label(&text).class("store-error").left().wrapped()),
            false => turn,
        };
        slot.add_page(&turn);
        slot.show_page(&turn);
        if let Some(old) = view.actions_now.replace(Some(turn)) {
            gtk::once_after(250, move || slot.remove_page(&old));
        }
    }

    fn render_detail(&self, details: &AppDetails, loading: bool) {
        let Some(item) = self.detail.item.borrow().clone() else { return };
        self.detail.clear_body();

        let or = |key: &str, otherwise: &str| {
            if item.text(key).is_empty() { otherwise.to_string() } else { item.text(key).to_string() }
        };
        let icon = gtk::icon(item.text("icon_name"), 72).unwrap_or_else(|| gtk::label(&or("glyph", "📦")).class("title-1"));
        let icon = icon.valign(Align::Start);

        let title = gtk::label(&if details.name.is_empty() { or("name", &details.id) } else { details.name.clone() })
            .class("title-1")
            .left()
            .wrapped();
        let mut chips = adw::wrapping_row(6)
            .wrap(&gtk::label(&or("category", "App")).class("store-badge"))
            .wrap(&gtk::label(backend_label(&item)).class("store-badge"));
        if !details.developer.is_empty() {
            chips = chips.wrap(&gtk::label(&format!("By {}", details.developer)).class("dim-label"));
        }
        if let Some(avg) = details.avg_rating {
            let text = format!("{} {:.1} ({})", store_details::stars_text(avg.round() as u8), avg, details.review_count);
            chips = chips.wrap(&gtk::label(&text).class("store-badge").class("stars"));
        }
        if let Some(total) = details.installs_total {
            chips = chips.wrap(&gtk::label(&format!("{} installs", store_details::format_count(total))).class("store-badge"));
        }

        let summary_text = if details.summary.is_empty() { or("desc", "") } else { details.summary.clone() };
        let summary = gtk::label(&summary_text).left().wrapped();

        let actions_slot = gtk::stack(150).grows_smoothly();
        adw::fade(&actions_slot);
        self.detail.actions_slot.replace(Some(actions_slot.clone()));

        let mut links = adw::wrapping_row(8);
        if !details.homepage.is_empty() {
            let url = details.homepage.clone();
            links = links.wrap(&on_click(gtk::button("🌐 Website ↗").class("touch-act"), move || open_url(&url)));
        }
        if !details.source_url.is_empty() && details.source_url != details.homepage {
            let url = details.source_url.clone();
            links = links.wrap(&on_click(gtk::button("💻 Source ↗").class("touch-act"), move || open_url(&url)));
        }
        let reviewed = !store_details::is_wilsons(&item);
        if reviewed && !details.youtube_search_url.is_empty() {
            let url = details.youtube_search_url.clone();
            links = links.wrap(&on_click(gtk::button("▶ YouTube Reviews ↗").class("touch-act"), move || open_url(&url)));
        }

        let hero_info = gtk::column(8)
            .hexpand()
            .size(220, -1)
            .with(&title)
            .with(&chips)
            .with(&summary)
            .with(&actions_slot)
            .with(&links);
        let hero = gtk::row(16).class("card").class("detail-hero").margins(0, 0, 0).with(&icon).with(&hero_info);
        self.detail.push(&hero);
        self.refresh_detail_actions();

        if loading {
            let spin = gtk::spinner();
            spin.spin(true);
            let loading_row = gtk::row(10)
                .class("card")
                .margins(0, 0, 0)
                .with(&spin.margins(12, 0, 12).left_margin(14))
                .with(&gtk::label("Loading screenshots, details, YouTube & written reviews…").class("dim-label").left().wrapped().margins(12, 14, 12));
            self.detail.push(&loading_row);
            return;
        }

        // Screenshots carousel
        if !details.screenshots.is_empty() {
            let section = gtk::column(8)
                .with(&gtk::label("Screenshots").class("detail-section").left());
            let strip = gtk::row(10);
            let mut urls = Vec::new();
            let mut pics = Vec::new();
            for (i, shot) in details.screenshots.iter().enumerate() {
                urls.push((shot.thumb_url.clone(), shot.full_url.clone(), shot.caption.clone()));
                let pic = gtk::picture_empty(Fit::Contain).size(300, 170);
                pics.push(pic.clone());
                let btn = gtk::button_with(&pic).class("shot-card").clipped().tooltip("Tap to view full screenshot");
                let me = self.me().clone();
                btn.on("clicked", move |_| {
                    if let Some(store) = me.upgrade() {
                        store.open_lightbox(i);
                    }
                    true
                });
                strip.clone().with(&btn);
            }
            self.detail.shot_urls.replace(urls);
            self.detail.shot_pics.replace(pics);
            self.detail.push(&section.with(&gtk::row_scroller(&strip)));
        }

        // About & facts
        let about_box = gtk::column(12).class("card").class("detail-card");
        // Text that can be selected would keep a finger from scrolling and from swiping back.
        about_box.clone().with(&gtk::label("About").class("detail-section").left());
        if !details.description.is_empty() {
            about_box.clone().with(&gtk::label(&details.description).class("detail-desc").left().wrapped());
        }
        if let Some(app) = store_details::about(&item)
            && !app.needs.is_empty()
        {
            let needs = gtk::column(2)
                .class("detail-fact")
                .with(&gtk::label("What you need").class("dim-label").left())
                .with(&gtk::label(app.needs).class("heading").left().wrapped());
            about_box.clone().with(&needs);
        }
        let mut facts = adw::wrapping_row(8);
        let add_fact = |row: Object, label: &str, val: &str| {
            if val.is_empty() {
                row
            } else {
                let chip = gtk::column(2)
                    .class("detail-fact")
                    .with(&gtk::label(label).class("dim-label").left())
                    .with(&gtk::label(val).class("heading").left().wrapped());
                row.wrap(&chip)
            }
        };
        facts = add_fact(facts, "Source", backend_label(&item));
        facts = add_fact(facts, "Version", &details.version);
        facts = add_fact(facts, "Download", &details.download_size);
        facts = add_fact(facts, "Installed Size", &details.installed_size);
        facts = add_fact(facts, "License", &details.license);
        if let Some(m) = details.installs_month {
            facts = add_fact(facts, "Monthly Installs", &store_details::format_count(m));
        }
        facts = add_fact(facts, "Package", item.text("pkg"));
        about_box.clone().with(&facts);
        self.detail.push(&about_box);

        if !details.release_notes.is_empty() {
            // The notes are Flathub's, and Arch may have another version.
            let rel_title = if details.version.is_empty() || store::backend(&item) != "flatpak" {
                "What's New".to_string()
            } else {
                format!("What's New in {}", details.version)
            };
            let rel_card = gtk::column(8)
                .class("card")
                .class("detail-card")
                .with(&gtk::label(&rel_title).class("detail-section").left())
                .with(&gtk::label(&details.release_notes).class("detail-desc").left().wrapped());
            self.detail.push(&rel_card);
        }

        if !reviewed {
            return;
        }

        // Top YouTube Reviews
        let yt_more_url = details.youtube_search_url.clone();
        let yt_header = adw::wrapping_row(8)
            .wrap(&gtk::label("▶ Top YouTube Reviews").class("detail-section").left().hexpand())
            .wrap(&on_click(gtk::button("More on YouTube ↗").class("touch-act"), move || open_url(&yt_more_url)));
        let yt_section = gtk::column(8).with(&yt_header);
        if details.videos.is_empty() {
            yt_section.clone().with(
                &gtk::label("No video reviews loaded right now — tap 'More on YouTube ↗' to browse reviews.")
                    .class("dim-label")
                    .left()
                    .wrapped(),
            );
        } else {
            let strip = gtk::row(12);
            let mut yt_pics = Vec::new();
            for vid in &details.videos {
                let (card, pic) = youtube_card(vid);
                yt_pics.push(pic);
                strip.clone().with(&card);
            }
            self.detail.yt_pics.replace(yt_pics);
            yt_section.clone().with(&gtk::row_scroller(&strip));
        }
        self.detail.push(&yt_section);

        // Written community reviews (ODRS), which are kept under the name an app has on Flathub
        if details.flathub_id.is_empty() {
            return;
        }
        let rev_heading = match details.avg_rating {
            Some(avg) => format!("★ Written Reviews  ·  {} {:.1} ({})", store_details::stars_text(avg.round() as u8), avg, details.review_count),
            None => "★ Written Reviews".to_string(),
        };
        let rev_section = gtk::column(10).with(&gtk::label(&rev_heading).class("detail-section").left());
        if details.reviews.is_empty() {
            rev_section.clone().with(
                &gtk::label("There are no written reviews to show right now.")
                    .class("card")
                    .class("detail-card")
                    .class("dim-label")
                    .left()
                    .wrapped(),
            );
        } else {
            for r in &details.reviews {
                rev_section.clone().with(&review_card(r));
            }
        }
        self.detail.push(&rev_section);
    }
}

fn youtube_card(vid: &VideoReview) -> (Object, Object) {
    let pic = gtk::picture_empty(Fit::Cover).size(240, 135).class("yt-thumb");
    let overlay = gtk::overlay(&pic);
    overlay.add_overlay(&gtk::label("▶").class("yt-play").centered());
    if !vid.duration.is_empty() {
        overlay.add_overlay(&gtk::label(&vid.duration).class("yt-dur").halign(Align::End).valign(Align::End));
    }
    let meta = match (vid.channel.is_empty(), vid.views.is_empty()) {
        (false, false) => format!("{} · {} views", vid.channel, vid.views),
        (false, true) => vid.channel.clone(),
        (true, false) => format!("{} views", vid.views),
        (true, true) => "YouTube".to_string(),
    };
    let inner = gtk::column(6)
        .size(240, 212) // A row that scrolls sideways has no room for titles that take more lines than one by themselves.
        .with(&overlay.clipped())
        .with(&gtk::label(&vid.title).class("heading").left().wrapped().lines_at_most(2))
        .with(&gtk::label(&meta).class("dim-label").left().cut_off());
    let url = vid.watch_url.clone();
    let card = on_click(gtk::button_with(&inner).class("yt-card").tooltip("Watch review on YouTube"), move || open_url(&url));
    (card, pic)
}

fn review_card(r: &WrittenReview) -> Object {
    let mut meta = vec![r.author.clone()];
    if !r.version.is_empty() {
        meta.push(format!("v{}", r.version));
    }
    if !r.date.is_empty() {
        meta.push(r.date.clone());
    }
    let mut top = gtk::row(8).with(&gtk::label(&store_details::stars_text(r.rating)).class("stars"));
    if !r.summary.is_empty() {
        top = top.with(&gtk::label(&r.summary).class("heading").left().wrapped().hexpand());
    }
    let card = gtk::column(6)
        .class("card")
        .class("review-card")
        .with(&top)
        .with(&gtk::label(&meta.join(" · ")).class("dim-label").left());
    if !r.body.is_empty() {
        card.clone().with(&gtk::label(&r.body).class("detail-desc").left().wrapped());
    }
    card
}
