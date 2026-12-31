//! Quick Look (`Spacebar`) and the live Properties / Details Inspector pane (`Ctrl+I`).

use crate::gtk::app as gtk_app;
use crate::gtk::{self, Align, Fit, Object, Screen};
use crate::window::{Place, Window};
use ashlar_native::files::{self, Entry, FileDetails, TagColor};
use ashlar_native::store_details::{self, LightboxSwipe};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const PREVIEW_TEXT_BYTES: usize = 32_768;
const PREVIEW_ARCHIVE_LINES: usize = 120;
const QUICK_IMAGE_SIZE: i32 = 960;

enum QuickPayload {
    Picture {
        width: usize,
        height: usize,
        pixels: Vec<u8>,
        full_dims: Option<(i32, i32)>,
    },
    Text {
        content: String,
        truncated: bool,
    },
    Archive {
        items: Vec<String>,
        total: usize,
    },
    Summary {
        details: Option<FileDetails>,
        measured: Option<(u64, usize)>,
    },
}

pub(crate) struct Inspector {
    pub pane: Object,
    pane_body: Object,
    measure_job: Cell<u32>,
    measure_stop: RefCell<Arc<AtomicBool>>,
    hash_stop: RefCell<Arc<AtomicBool>>,

    pub quick_page: Object,
    quick_title: Object,
    quick_sub: Object,
    quick_body: Object,
    quick_actions: Object,
    quick_prev: Object,
    quick_next: Object,
    quick_close: Object,
    quick_index: Cell<usize>,
    quick_job: Cell<u32>,
    quick_stop: RefCell<Arc<AtomicBool>>,
    pub quick_open: Cell<bool>,
}

impl Inspector {
    pub fn new() -> Inspector {
        let pane_body = gtk::column(10);
        let pane = gtk::scroller(&pane_body, false).class("files-inspector").size(248, 210);
        pane.show(false);

        let quick_title = gtk::label("").class("ql-title").cut_off().hexpand();
        let quick_sub = gtk::label("").class("ql-sub").wrapped().left();
        let quick_body = gtk::column(8).vexpand().hexpand();
        let quick_actions = gtk::row(8).halign(Align::Center);
        let quick_prev = gtk::button("‹ Prev").never_focused();
        let quick_next = gtk::button("Next ›").never_focused();
        let quick_close = gtk::button("Close").class("ends").never_focused().tooltip("Space or Esc");

        let top = gtk::row(8).with(&quick_title).with(&quick_prev).with(&quick_next).with(&quick_close);
        let quick_page = gtk::column(10)
            .class("files-quicklook")
            .vexpand()
            .hexpand()
            .with(&top)
            .with(&quick_sub)
            .with(&quick_body)
            .with(&quick_actions);

        Inspector {
            pane,
            pane_body,
            measure_job: Cell::new(0),
            measure_stop: RefCell::default(),
            hash_stop: RefCell::default(),
            quick_page,
            quick_title,
            quick_sub,
            quick_body,
            quick_actions,
            quick_prev,
            quick_next,
            quick_close,
            quick_index: Cell::new(0),
            quick_job: Cell::new(0),
            quick_stop: RefCell::default(),
            quick_open: Cell::new(false),
        }
    }

    pub fn connect(&self, window: &Window) {
        window.on_click(&self.quick_prev, |window| window.step_quick_look(-1));
        window.on_click(&self.quick_next, |window| window.step_quick_look(1));
        window.on_click(&self.quick_close, Window::close_quick_look);

        // Swipe left/right in Quick Look flips items; swipe down closes Quick Look.
        let swipe = gtk::first(gtk::drag_gesture());
        swipe.on(
            "drag-begin",
            window.handler(|window, values| {
                let (sx, sy) = (values[1].double(), values[2].double());
                if !window.inspector.quick_open.get()
                    || window.inspector.quick_page.has_button_at(sx, sy)
                    || store_details::back_edge_start(sx)
                {
                    values[0].object().leave();
                }
            }),
        );
        swipe.on(
            "drag-update",
            window.handler(|_, values| {
                if store_details::should_claim_lightbox_swipe(values[1].double(), values[2].double()) {
                    values[0].object().claim();
                }
            }),
        );
        swipe.on(
            "drag-end",
            window.handler(|window, values| {
                if !window.inspector.quick_open.get() {
                    return;
                }
                let len = window.entry_count();
                match store_details::lightbox_swipe(values[1].double(), values[2].double(), len) {
                    Some(LightboxSwipe::Next) => window.step_quick_look(1),
                    Some(LightboxSwipe::Prev) => window.step_quick_look(-1),
                    Some(LightboxSwipe::Close) => window.close_quick_look(),
                    None => {}
                }
            }),
        );
        self.quick_page.add_controller(swipe);
    }
}

impl Window {
    pub(crate) fn toggle_inspector(&self) {
        let show = !self.inspector.pane.is_visible();
        self.show_inspector(show);
    }

    pub(crate) fn show_inspector(&self, show: bool) {
        self.inspector.pane.show(show);
        self.info_toggle.turn(show);
        self.fit_inspector_layout();
        if show {
            self.refresh_inspector();
        } else {
            self.inspector.measure_stop.borrow().store(true, Ordering::Relaxed);
            self.inspector.hash_stop.borrow().store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn fit_inspector_layout(&self) {
        if !self.inspector.pane.is_visible() {
            return;
        }
        let width = self.window.width();
        // On narrow portrait / split-screen windows (< 640pt), stack Inspector neatly below the files list.
        let side_by_side = width == 0 || width >= 640;
        self.browser_box.set_across(side_by_side);
    }

    pub(crate) fn refresh_inspector(&self) {
        if !self.inspector.pane.is_visible() {
            return;
        }
        self.inspector.measure_stop.borrow().store(true, Ordering::Relaxed);
        self.inspector.hash_stop.borrow().store(true, Ordering::Relaxed);
        let job_id = self.inspector.measure_job.get().wrapping_add(1);
        self.inspector.measure_job.set(job_id);

        let body = &self.inspector.pane_body;
        body.empty_box();

        let head_close = gtk::icon_button("window-close-symbolic").class("ends").tooltip("Close details (Ctrl+I)").never_focused();
        self.on_click(&head_close, |window| window.show_inspector(false));
        let header = gtk::row(6)
            .with(&gtk::label("Details").class("insp-key").left().hexpand())
            .with(&head_close);
        let _ = body.clone().with(&header);

        let chosen = self.chosen();
        match &chosen[..] {
            [] => self.fill_place_inspector(job_id),
            [entry] => self.fill_single_inspector(entry, job_id),
            many => self.fill_multi_inspector(many, job_id),
        }
    }

    fn add_fact(body: &Object, key: &str, value: &str, selectable: bool) -> Object {
        let label = gtk::label(value).class("insp-val").left().anywhere();
        let label = if selectable { label.selectable() } else { label };
        let block = gtk::column(2).with(&gtk::label(key).class("insp-key").left()).with(&label);
        let _ = body.clone().with(&block);
        label
    }

    fn add_tag_picker(&self, body: &Object, targets: Vec<PathBuf>) {
        if targets.is_empty() || self.place() == Place::Trash {
            return;
        }
        let _ = body.clone().with(&gtk::label("COLOR TAG").class("insp-key").left());
        let row_top = gtk::row(4).even();
        let row_bot = gtk::row(4).even();
        let active = if targets.len() == 1 { self.tag_of(&targets[0]) } else { None };
        for (idx, color) in TagColor::ALL.into_iter().enumerate() {
            let btn = gtk::button(color.symbol()).class("tag-pick").tooltip(color.name()).never_focused();
            btn.set_class("suggested-action", active == Some(color));
            let paths = targets.clone();
            self.on_click(&btn, move |window| window.apply_tag(&paths, Some(color)));
            if idx < 4 {
                let _ = row_top.clone().with(&btn);
            } else {
                let _ = row_bot.clone().with(&btn);
            }
        }
        let clear = gtk::button("✕").class("tag-pick").tooltip("Clear tag").never_focused();
        self.on_click(&clear, move |window| window.apply_tag(&targets, None));
        let row_bot = row_bot.with(&clear);
        let _ = body.clone().with(&row_top).with(&row_bot);
    }

    fn fill_place_inspector(&self, _job_id: u32) {
        let body = &self.inspector.pane_body;
        let place = self.place();
        let (title, sub, folder) = match &place {
            Place::Folder(path) => (
                if *path == ashlar_native::home("") { "Home".into() } else { files::name_of(path) },
                "Folder".to_string(),
                Some(path.clone()),
            ),
            Place::Recent => ("Recent".into(), "Recently modified files".into(), None),
            Place::Tagged(color) => (format!("{} Tag", color.name()), "Tagged items".into(), None),
            Place::Trash => ("Trash".into(), "Deleted items".into(), None),
            Place::Found(root, words, filter) => (
                if words.is_empty() { "Filtered View".into() } else { format!("“{words}”") },
                format!("In {} ({:?})", files::name_of(root), filter),
                Some(root.clone()),
            ),
        };
        let icon = gtk_app::image(56);
        icon.set_file_icon(&title, true);
        let _ = body
            .clone()
            .with(&icon.halign(Align::Start))
            .with(&gtk::label(&title).class("insp-title").left().anywhere())
            .with(&gtk::label(&sub).class("insp-kind").left().anywhere());

        Self::add_fact(body, "ITEMS SHOWN", &format!("{}", self.entry_count()), false);

        if let Some(path) = folder {
            Self::add_fact(body, "LOCATION", &path.to_string_lossy(), true);
            if let Some((free, total)) = files::room_of(&path).filter(|(_, total)| *total > 0) {
                let used = total.saturating_sub(free);
                let bar = gtk::meter();
                bar.set_meter((used as f64 / total as f64).clamp(0.0, 1.0));
                Self::add_fact(
                    body,
                    "DRIVE CAPACITY",
                    &format!("{} free of {}", files::size_text(free), files::size_text(total)),
                    false,
                );
                let _ = body.clone().with(&bar);
            }
            if matches!(place, Place::Folder(_)) {
                let fav_text = if self.is_favorite(&path) { "Unpin from Favorites" } else { "Pin to Favorites" };
                let fav_btn = gtk::button(fav_text).never_focused();
                let target = path.clone();
                self.on_click(&fav_btn, move |window| window.toggle_favorite(&target));
                let term_btn = gtk::button("Open Terminal Here").never_focused();
                self.on_click(&term_btn, move |window| window.open_terminal_at(&path));
                let _ = body.clone().with(&fav_btn).with(&term_btn);
            }
        }
    }

    fn fill_single_inspector(&self, entry: &Entry, job_id: u32) {
        let body = &self.inspector.pane_body;
        let thumb = gtk_app::image(72);
        if let Some(texture) = self.cached_picture(&entry.path, entry.changed) {
            thumb.set_small_picture(&texture);
        } else {
            thumb.set_file_icon(&entry.name, entry.folder);
        }
        let kind = if entry.folder { "Folder".into() } else { gtk_app::kind_of_file(&entry.name) };
        let _ = body
            .clone()
            .with(&thumb.halign(Align::Start))
            .with(&gtk::label(&entry.name).class("insp-title").left().anywhere())
            .with(&gtk::label(&kind).class("insp-kind").left().anywhere());

        self.add_tag_picker(body, vec![entry.path.clone()]);

        let size_label = if entry.folder {
            Self::add_fact(body, "SIZE", "Calculating…", false).says()
        } else {
            Self::add_fact(body, "SIZE", &exact_size(entry.size), false)
        };
        // Re-set text after `.says()` so the running light activates on "Calculating…".
        if entry.folder {
            size_label.set_text("Calculating…");
            let stop = Arc::new(AtomicBool::new(false));
            self.inspector.measure_stop.replace(stop.clone());
            let path = entry.path.clone();
            self.work(
                move || files::measure(&[path], &stop),
                move |window, (bytes, count)| {
                    if window.inspector.measure_job.get() == job_id {
                        size_label.set_text(&format!("{} ({count} files)", files::size_text(bytes)));
                    }
                },
            );
        }

        if entry.is_picture()
            && let Some((w, h)) = gtk_app::picture_dimensions(&entry.path)
        {
            Self::add_fact(body, "DIMENSIONS", &format!("{w} × {h} px"), false);
        }

        if let Some(from) = &entry.from {
            Self::add_fact(body, "ORIGINAL LOCATION", &from.to_string_lossy(), true);
        } else {
            Self::add_fact(body, "LOCATION", &entry.path.to_string_lossy(), true);
        }

        if let Some(details) = FileDetails::of(&entry.path) {
            if let Some(goal) = &details.link_target {
                Self::add_fact(body, "POINTS TO", &goal.to_string_lossy(), true);
            }
            Self::add_fact(body, "MODIFIED", &details.modified, false);
            Self::add_fact(body, "ACCESSED", &details.accessed, false);
            Self::add_fact(body, "PERMISSIONS", &details.permissions_text(), false);

            if !details.folder && self.place() != Place::Trash {
                let exec_path = entry.path.clone();
                let me = self.me.clone();
                let toggle = crate::app::switch(details.executable, move |on| {
                    if let Some(window) = me.upgrade() {
                        if let Err(err) = files::set_executable(&exec_path, on) {
                            window.toast(&err);
                        } else {
                            window.refresh_inspector();
                        }
                    }
                });
                let exec_row = gtk::row(8)
                    .with(&gtk::label("Run as program").class("insp-val").left().hexpand())
                    .with(&toggle);
                let _ = body.clone().with(&exec_row);
            }
        }

        let copy_path = gtk::button("Copy Path").never_focused();
        let path_text = entry.path.to_string_lossy().into_owned();
        self.on_click(&copy_path, move |window| {
            gtk_app::copy(&path_text);
            window.toast("Copied path to clipboard");
        });
        let _ = body.clone().with(&copy_path);

        if !entry.folder {
            let hash_box = gtk::column(4);
            let hash_btn = gtk::button("Verify SHA-256").never_focused();
            let target = entry.path.clone();
            let slot = hash_box.faint();
            self.on_click(&hash_btn, move |window| {
                let Some(slot) = slot.get() else { return };
                slot.empty_box();
                let status = gtk::label("Calculating SHA-256…").class("insp-val").left().anywhere().says();
                status.set_text("Calculating SHA-256…");
                let _ = slot.clone().with(&status);
                let stop = Arc::new(AtomicBool::new(false));
                window.inspector.hash_stop.replace(stop.clone());
                let file = target.clone();
                let slot_done = slot.clone();
                window.work(
                    move || files::sha256_file(&file, &stop),
                    move |window, result| {
                        if window.inspector.measure_job.get() != job_id {
                            return;
                        }
                        slot_done.empty_box();
                        match result {
                            Ok(digest) => {
                                let lbl = gtk::label(&digest).class("insp-val").left().anywhere().selectable();
                                let copy_btn = gtk::button("Copy SHA-256").never_focused();
                                window.on_click(&copy_btn, move |window| {
                                    gtk_app::copy(&digest);
                                    window.toast("Copied SHA-256 checksum");
                                });
                                let _ = slot_done.clone().with(&gtk::label("SHA-256").class("insp-key").left()).with(&lbl).with(&copy_btn);
                            }
                            Err(err) if err != files::STOPPED => {
                                let _ = slot_done.clone().with(&gtk::label(&err).class("insp-val").left().anywhere());
                            }
                            Err(_) => {}
                        }
                    },
                );
            });
            let _ = hash_box.clone().with(&hash_btn);
            let _ = body.clone().with(&hash_box);
        }
    }

    fn fill_multi_inspector(&self, items: &[Entry], job_id: u32) {
        let body = &self.inspector.pane_body;
        let _ = body
            .clone()
            .with(&gtk::label(&format!("{} items selected", items.len())).class("insp-title").left().anywhere());

        let paths: Vec<PathBuf> = items.iter().map(|entry| entry.path.clone()).collect();
        self.add_tag_picker(body, paths.clone());

        let folders = items.iter().filter(|entry| entry.folder).count();
        let files_count = items.len() - folders;
        Self::add_fact(body, "SELECTION", &format!("{folders} folders, {files_count} files"), false);

        let size_label = Self::add_fact(body, "TOTAL SIZE", "Calculating…", false).says();
        size_label.set_text("Calculating…");
        let stop = Arc::new(AtomicBool::new(false));
        self.inspector.measure_stop.replace(stop.clone());
        self.work(
            move || files::measure(&paths, &stop),
            move |window, (bytes, total_files)| {
                if window.inspector.measure_job.get() == job_id {
                    size_label.set_text(&format!("{} ({total_files} files)", files::size_text(bytes)));
                }
            },
        );
    }

    // ---- Quick Look (`Spacebar`)

    pub(crate) fn toggle_quick_look(&self) {
        if self.inspector.quick_open.get() {
            self.close_quick_look();
        } else {
            self.open_quick_look();
        }
    }

    pub(crate) fn open_quick_look(&self) {
        let Some(index) = self.primary_chosen_index() else {
            self.toast("Select a file or folder first to preview it.");
            return;
        };
        self.inspector.quick_open.set(true);
        self.toasts.clear_toasts();
        self.show_quick_at(index);
        self.main_stack.show_page(&self.inspector.quick_page);
    }

    pub(crate) fn close_quick_look(&self) {
        if self.inspector.quick_open.replace(false) {
            self.inspector.quick_stop.borrow().store(true, Ordering::Relaxed);
            self.inspector.quick_job.set(self.inspector.quick_job.get().wrapping_add(1));
            self.main_stack.show_page(&self.browse_page);
            self.focus_cells();
        }
    }

    pub(crate) fn step_quick_look(&self, step: isize) {
        let count = self.entry_count();
        if count == 0 || !self.inspector.quick_open.get() {
            return;
        }
        let now = self.inspector.quick_index.get().min(count - 1);
        let next = (now as isize + step).rem_euclid(count as isize) as usize;
        self.select_single(next);
        self.show_quick_at(next);
    }

    fn show_quick_at(&self, index: usize) {
        let Some(entry) = self.entry_at(index) else { return };
        self.inspector.quick_index.set(index);
        let total = self.entry_count();
        self.inspector.quick_prev.enable(total > 1);
        self.inspector.quick_next.enable(total > 1);

        let job = self.inspector.quick_job.get().wrapping_add(1);
        self.inspector.quick_job.set(job);

        self.inspector.quick_title.set_text(&entry.name);
        let kind = if entry.folder { "Folder".into() } else { gtk_app::kind_of_file(&entry.name) };
        let size = if entry.folder { String::new() } else { format!("{}  ·  ", files::size_text(entry.size)) };
        self.inspector
            .quick_sub
            .set_text(&format!("{kind}  ·  {size}{}  ·  {} of {total}", entry.changed_text(), index + 1));

        self.inspector.quick_body.empty_box();
        self.inspector.quick_actions.empty_box();

        let loading = gtk::label("Loading preview…").centered().says();
        loading.set_text("Loading preview…");
        let _ = self.inspector.quick_body.clone().with(&loading.vexpand());

        // Context-aware Quick Look action buttons
        if self.place() != Place::Trash {
            let open_btn = gtk::button("Open").class("suggested-action").never_focused();
            self.on_click(&open_btn, move |window| {
                window.close_quick_look();
                window.open_at(index);
            });
            let _ = self.inspector.quick_actions.clone().with(&open_btn);

            if entry.is_picture() {
                let wall_path = entry.path.clone();
                let wall_btn = gtk::button("Set as Background").never_focused();
                self.on_click(&wall_btn, move |window| window.set_wallpaper(&wall_path));
                let _ = self.inspector.quick_actions.clone().with(&wall_btn);
            }
            if entry.is_archive() {
                let arch_path = entry.path.clone();
                let ext_btn = gtk::button("Extract Here").never_focused();
                self.on_click(&ext_btn, move |window| {
                    window.close_quick_look();
                    window.extract_file(&arch_path);
                });
                let _ = self.inspector.quick_actions.clone().with(&ext_btn);
            }
            if entry.is_installable() {
                let pkg_path = entry.path.clone();
                let inst_btn = gtk::button("Install App…").never_focused();
                self.on_click(&inst_btn, move |_| {
                    ashlar_native::spawn(&["/usr/local/bin/ashlar-pkg-install", &pkg_path.to_string_lossy()]);
                });
                let _ = self.inspector.quick_actions.clone().with(&inst_btn);
            }
        }

        let (entry_copy, stop) = (entry.clone(), Arc::new(AtomicBool::new(false)));
        self.inspector.quick_stop.replace(stop.clone()).store(true, Ordering::Relaxed);
        self.work(
            move || load_quick_payload(&entry_copy, &stop),
            move |window, payload| {
                if window.inspector.quick_job.get() != job || !window.inspector.quick_open.get() {
                    return;
                }
                window.render_quick_payload(&entry, payload);
            },
        );
    }

    fn render_quick_payload(&self, entry: &Entry, payload: QuickPayload) {
        let body = &self.inspector.quick_body;
        body.empty_box();
        match payload {
            QuickPayload::Picture { width, height, pixels, full_dims } => {
                if let Some((fw, fh)) = full_dims {
                    self.inspector.quick_sub.set_text(&format!(
                        "{}  ·  {fw} × {fh} px  ·  {}  ·  {}",
                        gtk_app::kind_of_file(&entry.name),
                        files::size_text(entry.size),
                        entry.changed_text()
                    ));
                }
                if let Some(texture) = gtk::texture_from_pixels(width, height, &pixels) {
                    let pic = gtk::picture(&texture, Fit::Contain).hexpand().vexpand();
                    let _ = body.clone().with(&pic);
                }
            }
            QuickPayload::Text { content, truncated } => {
                let view = gtk::text_view().as_log();
                view.text_buffer().begin_text(&content);
                let scroller = gtk::scroller(&view, false).class("ql-box").hexpand().vexpand();
                let _ = body.clone().with(&scroller);
                if truncated {
                    let _ = body
                        .clone()
                        .with(&gtk::label("Showing the first 32 KB. Open in Notepad to edit the full file.").class("dim-label").left());
                }
                if self.place() != Place::Trash && Path::new("/usr/local/bin/ashlar-tools").exists() {
                    let edit_path = entry.path.clone();
                    let edit_btn = gtk::button("Edit in Notepad").never_focused();
                    self.on_click(&edit_btn, move |window| {
                        window.close_quick_look();
                        ashlar_native::spawn(&["/usr/local/bin/ashlar-tools", "notepad", &edit_path.to_string_lossy()]);
                    });
                    let _ = self.inspector.quick_actions.clone().with(&edit_btn);
                }
            }
            QuickPayload::Archive { items, total } => {
                let header = gtk::label(&format!("Archive contents ({total} items)")).class("insp-key").left();
                let view = gtk::text_view().as_log();
                let mut listing = items.join("\n");
                if total > items.len() {
                    listing.push_str(&format!("\n… and {} more", total - items.len()));
                }
                view.text_buffer().begin_text(&listing);
                let scroller = gtk::scroller(&view, false).class("ql-box").hexpand().vexpand();
                let _ = body.clone().with(&header).with(&scroller);
            }
            QuickPayload::Summary { details, measured } => {
                let icon = gtk_app::image(96);
                icon.set_file_icon(&entry.name, entry.folder);
                let card = gtk::column(8).class("ql-box").centered().vexpand().with(&icon).with(&gtk::label(&entry.name).class("ql-title").wrapped().lines_centered());
                let info = match (&details, measured) {
                    (_, Some((bytes, files_count))) => format!("Folder  ·  {} across {files_count} files", files::size_text(bytes)),
                    (Some(d), None) => format!("{}  ·  Permissions {}", files::size_text(d.size), d.permissions_text()),
                    _ => files::size_text(entry.size),
                };
                let card = card.with(&gtk::label(&info).class("ql-sub").wrapped().lines_centered());
                let _ = body.clone().with(&card);
            }
        }
    }
}

fn exact_size(bytes: u64) -> String {
    let (short, exact) = (files::size_text(bytes), format!("{bytes} bytes"));
    if short == exact { short } else { format!("{short} ({exact})") }
}

fn load_quick_payload(entry: &Entry, stop: &AtomicBool) -> QuickPayload {
    if entry.is_picture()
        && let Some(pic) = gtk_app::read_picture(&entry.path, QUICK_IMAGE_SIZE)
    {
        let pixels = pic.pixels.chunks_exact(3).flat_map(|px| [px[0], px[1], px[2], 255]).collect();
        let full_dims = gtk_app::picture_dimensions(&entry.path);
        return QuickPayload::Picture { width: pic.width, height: pic.height, pixels, full_dims };
    }
    if entry.is_archive()
        && let Ok((items, total)) = files::list_archive(&entry.path, PREVIEW_ARCHIVE_LINES)
    {
        return QuickPayload::Archive { items, total };
    }
    if !entry.folder
        && entry.size <= 16_000_000
        && let Some((content, truncated)) = files::preview_text(&entry.path, PREVIEW_TEXT_BYTES)
    {
        return QuickPayload::Text { content, truncated };
    }
    let details = FileDetails::of(&entry.path);
    let measured = entry.folder.then(|| files::measure(std::slice::from_ref(&entry.path), stop));
    QuickPayload::Summary { details, measured }
}
