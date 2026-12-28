//! Full-spread app detail page and screenshot lightbox for the App Store.

use crate::app::on_click;
use crate::cards::{self, State, press_effect};
use crate::gtk::{self, Align, Fit, Object, Screen, app as adw};
use crate::window::{News, Store};
use ashlar_native::json::Json;
use ashlar_native::spawn;
use ashlar_native::store::{self, Action};
use ashlar_native::store_details::{self, AppDetails, VideoReview, WrittenReview};
use std::cell::{Cell, RefCell};
use std::path::Path;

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
    pub item: RefCell<Option<Json>>,
    pub req_id: Cell<u64>,
    actions_slot: RefCell<Option<Object>>,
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
            item: RefCell::new(None),
            req_id: Cell::new(0),
            actions_slot: RefCell::new(None),
            shot_pics: RefCell::default(),
            shot_urls: RefCell::default(),
            yt_pics: RefCell::default(),
            children: RefCell::default(),
        }
    }

    pub fn connect(&self, store: &Store) {
        store.on_click(&self.lightbox_prev, |store| store.step_lightbox(-1));
        store.on_click(&self.lightbox_next, |store| store.step_lightbox(1));
    }

    fn clear_body(&self) {
        for old in self.children.take() {
            self.body.take_out(&old);
        }
        self.actions_slot.take();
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

fn open_url(url: &str) {
    if !url.is_empty() {
        spawn(&["/usr/local/bin/ashlar-browser", url]);
    }
}

impl Store {
    pub fn open_detail(&self, item: &Json) {
        let req_id = self.detail.req_id.get().wrapping_add(1);
        self.detail.req_id.set(req_id);
        self.detail.item.replace(Some(item.clone()));
        self.detail.shot_urls.take();
        self.detail.showing.set(Page::Detail);
        self.detail.scroller.scroll_to_top();
        self.set_header_for(Page::Detail);
        self.stack.show_page(&self.detail.page);

        let initial = AppDetails {
            id: item.text("id").to_string(),
            name: item.text("name").to_string(),
            summary: item.text("desc").to_string(),
            description: item.text("desc").to_string(),
            youtube_search_url: format!(
                "https://www.youtube.com/results?search_query={}",
                store_details::url_encode(&format!("{} app review", item.text("name")))
            ),
            ..AppDetails::default()
        };
        self.render_detail(&initial, true);

        let item_bg = item.clone();
        let news = self.news.clone();
        std::thread::spawn(move || {
            let details = store_details::fetch_details(&item_bg);
            news.send(News::Details { req_id, details });
        });
    }

    pub fn close_detail(&self) {
        if self.detail.showing.get() == Page::Lightbox {
            self.detail.showing.set(Page::Detail);
            self.set_header_for(Page::Detail);
            self.stack.show_page(&self.detail.page);
            return;
        }
        self.detail.showing.set(Page::Main);
        self.detail.req_id.set(self.detail.req_id.get().wrapping_add(1));
        self.set_header_for(Page::Main);
        self.switch_to(self.tab.get());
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

    fn step_lightbox(&self, delta: isize) {
        let len = self.detail.shot_urls.borrow().len();
        if len == 0 {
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
        drop(urls);
        let label = if caption.is_empty() {
            format!("Screenshot {} of {len}", index + 1)
        } else {
            format!("{}  ({}/{len})", caption, index + 1)
        };
        self.detail.lightbox_caption.set_text(&label);
        self.detail.lightbox_prev.enable(len > 1);
        self.detail.lightbox_next.enable(len > 1);

        let req_id = self.detail.req_id.get();
        let news = self.news.clone();
        std::thread::spawn(move || {
            if let Some(path) = store_details::download_media(&full).or_else(|| store_details::download_media(&thumb)) {
                news.send(News::Media { req_id, kind: MediaKind::ShotFull, index, path });
            }
        });
    }

    pub fn refresh_detail_actions(&self) {
        let Some(item) = self.detail.item.borrow().clone() else { return };
        let Some(slot) = self.detail.actions_slot.borrow().clone() else { return };
        let id = item.text("id");
        let installed = self.installed.borrow().has(&item);
        let job = self.jobs.borrow().get(id).cloned();
        let state = job.as_ref().map(|j| j.state);
        let text = job.map(|j| j.text).unwrap_or_default();
        let failed = state == Some(State::Failed);

        let bar = match state {
            Some(State::Waiting | State::Running) => {
                let doing = gtk::label(&text).class("store-job-label");
                let meter = gtk::row(0).class("store-bar");
                meter.set_class("running", state == Some(State::Running));
                gtk::column(6).class("store-job").with(&doing).with(&meter)
            }
            Some(State::Done) => gtk::row(8).with(&gtk::label(&text).class("store-done")),
            _ if installed => {
                let item_l = item.clone();
                let item_p = item.clone();
                let item_r = item.clone();
                let launch_btn = press_effect(on_click(gtk::button("Launch").class("suggested-action").class("touch-act"), move || {
                    cards::launch(&item_l);
                }));
                let me_p = self.me().clone();
                let pin_btn = press_effect(on_click(gtk::button("Pin to Home").class("touch-act"), move || {
                    store::pin(&item_p);
                    if let Some(store) = me_p.upgrade() {
                        store.show_done(item_p.text("id"), "✓ On Home");
                    }
                }));
                let me_r = self.me().clone();
                let rm_btn = press_effect(on_click(gtk::button("Remove").class("destructive-action").class("touch-act"), move || {
                    if let Some(store) = me_r.upgrade() {
                        store.start_job(&item_r, Action::Remove);
                    }
                }));
                adw::wrapping_row(8).wrap(&launch_btn).wrap(&pin_btn).wrap(&rm_btn)
            }
            _ => {
                let item_i = item.clone();
                let me_i = self.me().clone();
                let label = if failed { "Try again" } else { "Install" };
                let btn = press_effect(on_click(gtk::button(label).class("suggested-action").class("touch-act"), move || {
                    if let Some(store) = me_i.upgrade() {
                        store.start_job(&item_i, Action::Install);
                    }
                }));
                let row = adw::wrapping_row(8).wrap(&btn);
                if failed {
                    row.wrap(&gtk::label(&text).class("store-error").left().wrapped())
                } else {
                    row
                }
            }
        };
        slot.add_page(&bar);
        slot.show_page(&bar);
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
        if !details.youtube_search_url.is_empty() {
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
        about_box.clone().with(&gtk::label("About").class("detail-section").left());
        if !details.description.is_empty() {
            about_box.clone().with(&gtk::label(&details.description).class("detail-desc").left().wrapped().selectable());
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
            let rel_title = if details.version.is_empty() {
                "What's New".to_string()
            } else {
                format!("What's New in {}", details.version)
            };
            let rel_card = gtk::column(8)
                .class("card")
                .class("detail-card")
                .with(&gtk::label(&rel_title).class("detail-section").left())
                .with(&gtk::label(&details.release_notes).class("detail-desc").left().wrapped().selectable());
            self.detail.push(&rel_card);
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

        // Written community reviews (ODRS)
        let rev_heading = match details.avg_rating {
            Some(avg) => format!("★ Written Reviews  ·  {} {:.1} ({})", store_details::stars_text(avg.round() as u8), avg, details.review_count),
            None => "★ Written Reviews".to_string(),
        };
        let rev_section = gtk::column(10).with(&gtk::label(&rev_heading).class("detail-section").left());
        if details.reviews.is_empty() {
            rev_section.clone().with(
                &gtk::label("No community written reviews are available for this app yet.")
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
        .size(240, -1)
        .with(&overlay.clipped())
        .with(&gtk::label(&vid.title).class("heading").left().wrapped())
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
        card.clone().with(&gtk::label(&r.body).class("detail-desc").left().wrapped().selectable());
    }
    card
}
