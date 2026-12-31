//! Context menus (`GtkPopover`) for mouse right-click, touch long-press, and toolbar `+ New` / `More ⋯` buttons,
//! plus Batch Rename, Compress Archive, and New File inline dialogs.

use crate::gtk::app as gtk_app;
use crate::gtk::{self, Object, Screen};
use crate::window::{Place, ViewMode, Window};
use ashlar_native::files::{self, ArchiveKind, BatchMode, TagColor, Undo};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// A longer menu scrolls, or its end would be below the screen.
const MOST_HIGH: i32 = 480;

impl Window {
    fn menu_item(&self, box_col: &Object, icon: &str, label: &str, shortcut: &str, destructive: bool, call: impl Fn(&Window) + 'static) {
        let mut row = gtk::row(10);
        if !icon.is_empty() {
            row = row.with(&gtk::icon_or(icon, 16, ""));
        }
        row = row.with(&gtk::label(label).left().hexpand());
        if !shortcut.is_empty() {
            row = row.with(&gtk::label(shortcut).class("menu-key"));
        }
        let btn = gtk::button_with(&row).class("menu-row").class("flat").hexpand().never_focused();
        if destructive {
            btn.set_class("ends", true);
        }
        self.on_click(&btn, move |window| {
            window.popover.popdown();
            call(window);
        });
        let _ = box_col.clone().with(&btn);
    }

    fn menu_sep(box_col: &Object) {
        let _ = box_col.clone().with(&gtk::separator().margins(3, 6, 3));
    }

    /// Opens the `+ New` creation popover below `anchor`.
    pub(crate) fn open_new_menu(&self, anchor: &Object) {
        let Place::Folder(_) = self.place() else { return };
        let menu = gtk::column(2).class("files-menu");
        self.menu_item(&menu, "folder-new-symbolic", "New Folder…", "Ctrl+Shift+N", false, Window::ask_new_folder);
        Self::menu_sep(&menu);
        self.menu_item(&menu, "text-x-generic", "Text Document (.txt)…", "", false, |window| {
            window.ask_new_file("Untitled.txt", "", false);
        });
        self.menu_item(&menu, "text-x-generic", "Markdown Note (.md)…", "", false, |window| {
            window.ask_new_file("Note.md", "# Note\n\n", false);
        });
        self.menu_item(&menu, "utilities-terminal", "Shell Script (.sh)…", "", false, |window| {
            window.ask_new_file("script.sh", "#!/usr/bin/env bash\nset -euo pipefail\n\n", true);
        });
        self.popup_below(anchor, &menu);
    }

    /// Opens the `More ⋯` actions menu below `anchor` (either for the selected items or the current folder).
    pub(crate) fn open_more_menu(&self, anchor: &Object) {
        if self.chosen().is_empty() {
            let menu = self.build_background_menu();
            self.popup_below(anchor, &menu);
        } else {
            let menu = self.build_item_menu();
            self.popup_below(anchor, &menu);
        }
    }

    /// Opens the context menu for the selected item(s) at `(x, y)` relative to `from_widget`.
    pub(crate) fn popup_item_menu(&self, from_widget: &Object, (x, y): (f64, f64)) {
        if self.chosen().is_empty() {
            return;
        }
        let menu = self.build_item_menu();
        self.popup_from(from_widget, (x, y), &menu);
    }

    /// Opens the empty-background folder context menu at `(x, y)` relative to `from_widget`.
    pub(crate) fn popup_background_menu(&self, from_widget: &Object, (x, y): (f64, f64)) {
        let menu = self.build_background_menu();
        self.popup_from(from_widget, (x, y), &menu);
    }

    /// Opens a sidebar item's context menu (Open in New Tab / Window, Pin / Unpin, Empty Trash).
    pub(crate) fn popup_side_folder_menu(&self, from_widget: &Object, folder: PathBuf, is_fav: bool) {
        let menu = gtk::column(2).class("files-menu");
        let p1 = folder.clone();
        self.menu_item(&menu, "folder-open-symbolic", "Open", "", false, move |window| window.go_to(&p1));
        let p2 = folder.clone();
        self.menu_item(&menu, "tab-new-symbolic", "Open in New Tab", "Middle-click", false, move |window| {
            window.new_tab(Place::Folder(p2.clone()), true);
        });
        let p3 = folder.clone();
        self.menu_item(&menu, "window-new-symbolic", "Open in New Window", "", false, move |_| {
            ashlar_native::spawn(&["/usr/local/bin/ashlar-files", "--new", &p3.to_string_lossy()]);
        });
        Self::menu_sep(&menu);
        let p4 = folder.clone();
        let pin_label = if is_fav { "Remove from Favorites" } else { "Pin to Favorites" };
        self.menu_item(&menu, "starred-symbolic", pin_label, "", false, move |window| window.toggle_favorite(&p4));
        self.menu_item(&menu, "utilities-terminal", "Open Terminal Here", "", false, move |window| window.open_terminal_at(&folder));
        self.popup_below(from_widget, &menu);
    }

    pub(crate) fn popup_side_trash_menu(&self, from_widget: &Object) {
        let menu = gtk::column(2).class("files-menu");
        self.menu_item(&menu, "user-trash", "Open Trash", "", false, |window| window.go(Place::Trash));
        Self::menu_sep(&menu);
        self.menu_item(&menu, "user-trash-symbolic", "Empty the Trash…", "", true, |window| {
            window.go(Place::Trash);
            window.later(120, |window| window.ask_delete(true));
        });
        self.popup_below(from_widget, &menu);
    }

    fn build_item_menu(&self) -> Object {
        let menu = gtk::column(2).class("files-menu");
        let chosen = self.chosen();
        let place = self.place();
        if chosen.is_empty() {
            return menu;
        }

        if place == Place::Trash {
            self.menu_item(&menu, "edit-undo-symbolic", "Restore", "", false, Window::put_back);
            self.menu_item(&menu, "document-properties-symbolic", "Details / Get Info", "Ctrl+I", false, |window| {
                window.show_inspector(true);
            });
            Self::menu_sep(&menu);
            self.menu_item(&menu, "edit-delete-symbolic", "Delete Forever…", "Del", true, |window| window.ask_delete(false));
            return menu;
        }

        let single = if let [only] = &chosen[..] { Some(only.clone()) } else { None };

        if let Some(entry) = &single {
            if let Some(idx) = self.primary_chosen_index() {
                self.menu_item(&menu, "document-open-symbolic", "Open", "Enter", false, move |window| window.open_at(idx));
            }
            if entry.folder {
                let folder = entry.path.clone();
                let folder_win = entry.path.clone();
                self.menu_item(&menu, "tab-new-symbolic", "Open in New Tab", "Middle-click", false, move |window| {
                    window.new_tab(Place::Folder(folder.clone()), true);
                });
                self.menu_item(&menu, "window-new-symbolic", "Open in New Window", "", false, move |_| {
                    ashlar_native::spawn(&["/usr/local/bin/ashlar-files", "--new", &folder_win.to_string_lossy()]);
                });
            } else {
                self.menu_item(&menu, "applications-other-symbolic", "Open With…", "", false, Window::ask_app);
            }
            self.menu_item(&menu, "view-reveal-symbolic", "Quick Preview", "Space", false, Window::open_quick_look);

            if !matches!(place, Place::Folder(_))
                && let Some(parent) = entry.path.parent().map(Path::to_path_buf)
            {
                let target = entry.path.clone();
                self.menu_item(&menu, "folder-visiting-symbolic", "Show in Enclosing Folder", "", false, move |window| {
                    window.reveal_in_folder(&parent, &target);
                });
            }

            if entry.is_installable() {
                let pkg = entry.path.clone();
                self.menu_item(&menu, "system-software-install-symbolic", "Install App…", "", false, move |_| {
                    ashlar_native::spawn(&["/usr/local/bin/ashlar-pkg-install", &pkg.to_string_lossy()]);
                });
            }
            if entry.is_picture() {
                let pic = entry.path.clone();
                self.menu_item(&menu, "preferences-desktop-wallpaper-symbolic", "Set as Desktop Background", "", false, move |window| {
                    window.set_wallpaper(&pic);
                });
            }
            if entry.folder {
                let term_dir = entry.path.clone();
                self.menu_item(&menu, "utilities-terminal", "Open Terminal Here", "", false, move |window| {
                    window.open_terminal_at(&term_dir);
                });
                let fav_dir = entry.path.clone();
                let fav_label = if self.is_favorite(&fav_dir) { "Remove from Favorites" } else { "Pin to Favorites" };
                self.menu_item(&menu, "starred-symbolic", fav_label, "", false, move |window| {
                    window.toggle_favorite(&fav_dir);
                });
            }
        } else {
            self.menu_item(&menu, "object-select-symbolic", &format!("{} Items Selected", chosen.len()), "", false, |window| {
                window.show_inspector(true);
            });
        }

        if !self.is_select_mode() {
            self.menu_item(&menu, "selection-mode-symbolic", "Select Multiple", "", false, |window| {
                window.set_select_mode(true);
            });
        }

        Self::menu_sep(&menu);
        self.menu_item(&menu, "edit-cut-symbolic", "Cut", "Ctrl+X", false, |window| window.take(true));
        self.menu_item(&menu, "edit-copy-symbolic", "Copy", "Ctrl+C", false, |window| window.take(false));
        self.menu_item(&menu, "edit-paste-symbolic", "Duplicate", "Ctrl+D", false, Window::duplicate_chosen);
        if matches!(place, Place::Folder(_)) {
            self.menu_item(&menu, "insert-link-symbolic", "Create Link (Shortcut)", "", false, Window::link_chosen);
        }
        self.menu_item(&menu, "text-x-generic-symbolic", "Copy Path", "Ctrl+Shift+C", false, Window::copy_chosen_paths);

        let rename_label = if chosen.len() > 1 { "Rename All…" } else { "Rename…" };
        self.menu_item(&menu, "document-edit-symbolic", rename_label, "F2", false, Window::ask_name);

        Self::menu_sep(&menu);
        if let Some(entry) = &single
            && entry.is_archive()
        {
            let arch = entry.path.clone();
            self.menu_item(&menu, "package-x-generic-symbolic", "Extract Here", "", false, move |window| {
                window.extract_file(&arch);
            });
        }
        self.menu_item(&menu, "package-x-generic-symbolic", "Compress to Archive…", "", false, Window::ask_compress);

        if Path::new("/usr/local/bin/localsend").exists() {
            let send_paths: Vec<PathBuf> = chosen.iter().map(|e| e.path.clone()).collect();
            self.menu_item(&menu, "send-to-symbolic", "Share with LocalSend", "", false, move |_| {
                let mut args = vec!["/usr/local/bin/localsend".to_string()];
                args.extend(send_paths.iter().map(|p| p.to_string_lossy().into_owned()));
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                ashlar_native::spawn(&refs);
            });
        }

        // Finder-style Color Tag row directly inside the context menu!
        Self::menu_sep(&menu);
        let tag_paths: Vec<PathBuf> = chosen.iter().map(|e| e.path.clone()).collect();
        let active_tag = single.as_ref().and_then(|e| self.tag_of(&e.path));
        let tag_row = gtk::row(3).margins(2, 8, 2);
        for color in TagColor::ALL {
            let dot = gtk::button(color.symbol()).class("tag-pick").tooltip(color.name()).never_focused();
            dot.set_class("suggested-action", active_tag == Some(color));
            let paths = tag_paths.clone();
            self.on_click(&dot, move |window| {
                window.popover.popdown();
                window.apply_tag(&paths, Some(color));
            });
            let _ = tag_row.clone().with(&dot);
        }
        let clear_dot = gtk::button("✕").class("tag-pick").tooltip("Clear tag").never_focused();
        self.on_click(&clear_dot, move |window| {
            window.popover.popdown();
            window.apply_tag(&tag_paths, None);
        });
        let _ = tag_row.clone().with(&clear_dot);
        let _ = menu.clone().with(&tag_row);

        Self::menu_sep(&menu);
        self.menu_item(&menu, "document-properties-symbolic", "Properties / Get Info", "Ctrl+I", false, |window| {
            window.show_inspector(true);
        });
        self.menu_item(&menu, "user-trash-symbolic", "Move to Trash", "Del", true, Window::to_trash);
        gtk::list_scroller(&menu, MOST_HIGH)
    }

    fn build_background_menu(&self) -> Object {
        let menu = gtk::column(2).class("files-menu");
        let place = self.place();
        if let Place::Folder(folder) = &place {
            self.menu_item(&menu, "folder-new-symbolic", "New Folder…", "Ctrl+Shift+N", false, Window::ask_new_folder);
            self.menu_item(&menu, "document-new-symbolic", "New Text File…", "", false, |window| {
                window.ask_new_file("Untitled.txt", "", false);
            });
            if self.can_paste() {
                self.menu_item(&menu, "edit-paste-symbolic", "Paste", "Ctrl+V", false, Window::paste);
            }
            Self::menu_sep(&menu);
            let dir_tab = folder.clone();
            self.menu_item(&menu, "tab-new-symbolic", "Open Folder in New Tab", "Ctrl+T", false, move |window| {
                window.new_tab(Place::Folder(dir_tab.clone()), true);
            });
            let dir_term = folder.clone();
            self.menu_item(&menu, "utilities-terminal", "Open Terminal Here", "", false, move |window| {
                window.open_terminal_at(&dir_term);
            });
            let dir_fav = folder.clone();
            let pin_text = if self.is_favorite(&dir_fav) { "Remove from Favorites" } else { "Pin to Favorites" };
            self.menu_item(&menu, "starred-symbolic", pin_text, "", false, move |window| {
                window.toggle_favorite(&dir_fav);
            });
            Self::menu_sep(&menu);
        } else if place == Place::Trash {
            self.menu_item(&menu, "user-trash-symbolic", "Empty the Trash…", "", true, |window| window.ask_delete(true));
            Self::menu_sep(&menu);
        }

        let next_view = match self.view_mode() {
            ViewMode::List => ("Show as Grid", ViewMode::Grid),
            ViewMode::CompactGrid | ViewMode::Grid => ("Show as Large Grid", ViewMode::LargeGrid),
            ViewMode::LargeGrid => ("Show as Details List", ViewMode::List),
        };
        self.menu_item(&menu, "view-grid-symbolic", next_view.0, "", false, move |window| {
            window.set_view_mode(next_view.1);
        });
        let hidden_label = if self.shows_hidden() { "Hide Hidden Files" } else { "Show Hidden Files" };
        self.menu_item(&menu, "view-reveal-symbolic", hidden_label, "Ctrl+H", false, Window::toggle_hidden);
        self.menu_item(&menu, "edit-select-all-symbolic", "Select All", "Ctrl+A", false, Window::select_all_toggle);
        self.menu_item(&menu, "view-refresh-symbolic", "Refresh", "F5", false, Window::list);
        if self.has_undo() {
            self.menu_item(&menu, "edit-undo-symbolic", "Undo Last Action", "Ctrl+Z", false, Window::take_back);
        }
        Self::menu_sep(&menu);
        self.menu_item(&menu, "document-properties-symbolic", "Folder Info", "Ctrl+I", false, |window| {
            window.clear_selection();
            window.show_inspector(true);
        });
        gtk::list_scroller(&menu, MOST_HIGH)
    }

    // ---- Inline prompts for New File, Batch Rename and Archive Compression

    pub(crate) fn ask_new_file(&self, suggested: &str, contents: &'static str, executable: bool) {
        let Place::Folder(folder) = self.place() else { return };
        let free = files::name_of(&files::free_name(&folder.join(suggested)));
        let stem = files::stem_length(&free);
        let letters = free[..stem].chars().count();
        self.question_name("Name of the new file", &free, letters, "Create", move |window, name| {
            let made = files::make_file(&folder, name, contents, executable)?;
            window.record_undo(vec![Undo::Made(made.clone())]);
            window.select_when_listed(vec![made]);
            window.list();
            Ok(())
        });
    }

    pub(crate) fn ask_batch_rename(&self, paths: Vec<PathBuf>) {
        let first_name = paths.first().map(|p| files::name_of(p)).unwrap_or_else(|| "Item".into());
        let stem = files::stem_length(&first_name);
        let default_base = first_name[..stem].trim().to_string();

        let mode_pick = gtk::choice(&["Number them".into(), "Replace text".into()], 0);
        let field_a = gtk::text_field("Base name or text to find").hexpand();
        field_a.type_in(if default_base.is_empty() { "Item" } else { &default_base });
        let field_b = gtk::text_field("Start at 1 (or replacement text)").hexpand();
        field_b.type_in("1");

        let m_watch = mode_pick.faint();
        let fb_watch = field_b.clone();
        mode_pick.on("notify::selected", move |_| {
            if m_watch.get().is_some_and(|mode| mode.chosen() == 0) {
                fb_watch.type_in("1");
            } else {
                fb_watch.clear_typed();
            }
            true
        });

        let (mp, fa, fb) = (mode_pick.clone(), field_a.clone(), field_b.clone());
        let apply = Rc::new(move |window: &Window| {
            let mode = if mp.chosen() == 0 {
                let start = fb.typed().trim().parse::<usize>().unwrap_or(1);
                BatchMode::Numbered { base: fa.typed().trim().to_string(), start }
            } else {
                BatchMode::Replace { find: fa.typed(), with: fb.typed() }
            };
            match files::batch_rename(&paths, &mode) {
                Ok(outcome) => {
                    let new_paths: Vec<PathBuf> = outcome
                        .undo
                        .iter()
                        .filter_map(|step| if let Undo::Moved(now, _) = step { Some(now.clone()) } else { None })
                        .filter(|now| now.symlink_metadata().is_ok()) // not the names in between
                        .collect();
                    for step in &outcome.undo {
                        if let Undo::Moved(now, old) = step {
                            window.move_tag_path(old, now);
                        }
                    }
                    window.record_undo(outcome.undo);
                    window.select_when_listed(new_paths);
                    window.end_question();
                    window.list();
                    window.told(&format!("Renamed {} items", outcome.done));
                }
                Err(error) => window.toast(&error),
            }
        });

        let done = gtk::button("Rename All").class("suggested-action").hexpand();
        let cancel = gtk::button("Cancel").hexpand();
        let run_btn = apply.clone();
        self.on_click(&done, move |window| run_btn(window));
        field_a.on("activate", self.handler({
            let run_a = apply.clone();
            move |window, _| run_a(window)
        }));
        field_b.on("activate", self.handler(move |window, _| apply(window)));
        self.on_click(&cancel, Window::end_question);

        let bar = gtk_app::wrapping_row(8)
            .class("files-ask")
            .wrap(&gtk::label(&format!("Rename {} items:", self.chosen().len())).left())
            .wrap(&mode_pick)
            .wrap(&field_a)
            .wrap(&field_b)
            .wrap(&done)
            .wrap(&cancel);
        self.show_custom_question(bar);
        field_a.focus();
    }

    pub(crate) fn ask_compress(&self) {
        let chosen = self.chosen();
        if chosen.is_empty() || self.place() == Place::Trash {
            return;
        }
        let target_folder = match self.place() {
            Place::Folder(folder) => folder,
            _ => chosen[0].path.parent().map_or_else(|| ashlar_native::home(""), Path::to_path_buf),
        };
        let default_stem = if let [only] = &chosen[..] {
            let s = if only.folder { &only.name[..] } else { &only.name[..files::stem_length(&only.name)] };
            if s.is_empty() { "Archive".to_string() } else { s.to_string() }
        } else {
            files::name_of(&target_folder)
        };

        let name_field = gtk::text_field("Archive name").hexpand();
        name_field.type_in(&default_stem);
        let formats: Vec<String> = ArchiveKind::ALL.iter().map(|(_, ext)| (*ext).to_string()).collect();
        let kind_pick = gtk::choice(&formats, 0);

        let paths: Vec<PathBuf> = chosen.into_iter().map(|e| e.path).collect();
        let (nf, kp) = (name_field.clone(), kind_pick.clone());
        let pack = Rc::new(move |window: &Window| {
            let archive_name = nf.typed().trim().to_string();
            if let Err(err) = files::valid_name(&archive_name) {
                window.toast(&err);
                return;
            }
            let kind = ArchiveKind::ALL[kp.chosen().min(ArchiveKind::ALL.len() - 1)].0;
            window.end_question();
            window.compress_paths(paths.clone(), target_folder.clone(), archive_name, kind);
        });

        let create_btn = gtk::button("Compress").class("suggested-action").hexpand();
        let cancel_btn = gtk::button("Cancel").hexpand();
        let pack_click = pack.clone();
        self.on_click(&create_btn, move |window| pack_click(window));
        name_field.on("activate", self.handler(move |window, _| pack(window)));
        self.on_click(&cancel_btn, Window::end_question);

        let letters = default_stem.chars().count();
        let row = gtk_app::wrapping_row(8)
            .class("files-ask")
            .wrap(&gtk::label("Create archive:").left())
            .wrap(&name_field)
            .wrap(&kind_pick)
            .wrap(&create_btn)
            .wrap(&cancel_btn);
        self.show_custom_question(row);
        name_field.focus();
        name_field.select_first(letters);
    }
}
