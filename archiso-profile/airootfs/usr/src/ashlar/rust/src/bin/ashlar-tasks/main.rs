//! ashlar-tasks — Task Manager for Ashlar OS: see CPU/memory usage and end or force-quit
//! apps that refuse to close.

#[path = "../ashlar-settings/app.rs"]
#[allow(dead_code)] // Settings uses the rest of it.
mod app;
#[path = "../ashlar-shell-host/gtk.rs"]
#[allow(dead_code)] // The shell uses the rest of it.
mod gtk;

use ashlar_native::tasks::{
    self, Monitor, Signal, Snapshot, SortBy, TaskEntry, format_cpu, format_memory, sort_entries,
    stop_pids,
};
use gtk::{Align, Object, app as window};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const ID: &str = "com.ashlar.Tasks";

struct State {
    monitor: Monitor,
    latest: Option<Snapshot>,
    show_all: bool,
    sort_by: SortBy,
    sort_asc: bool,
    filter: String,
    selected_key: Option<String>,
    selected_entry: Option<TaskEntry>,
    busy_sampling: bool,
    status_override: Option<String>,
}

struct Ui {
    cpu_value: Object,
    cpu_bar: Object,
    mem_value: Object,
    mem_bar: Object,
    tab_apps: Object,
    tab_all: Object,
    sort_name: Object,
    sort_cpu: Object,
    sort_mem: Object,
    list_box: Object,
    rows: RefCell<Vec<Object>>,
    status: Object,
    btn_end: Object,
    btn_force: Object,
    refreshing_tabs: Cell<bool>,
    state: RefCell<State>,
}

impl Ui {
    fn refresh(self: &Rc<Self>) {
        let mut monitor = {
            let mut st = self.state.borrow_mut();
            if st.busy_sampling {
                return;
            }
            st.busy_sampling = true;
            st.monitor.clone()
        };
        let ui = Rc::downgrade(self);
        gtk::in_background(
            move || {
                let snap = monitor.sample();
                (monitor, snap)
            },
            move |(monitor, snap)| {
                let Some(ui) = ui.upgrade() else { return };
                {
                    let mut st = ui.state.borrow_mut();
                    st.monitor = monitor;
                    st.latest = Some(snap);
                    st.busy_sampling = false;
                }
                ui.render();
            },
        );
    }

    fn render(self: &Rc<Self>) {
        let (summary, mut entries, selected_key) = {
            let st = self.state.borrow();
            let Some(snap) = st.latest.as_ref() else {
                return;
            };
            let source = if st.show_all { &snap.all } else { &snap.apps };
            let query = st.filter.trim().to_lowercase();
            let filtered: Vec<TaskEntry> = source
                .iter()
                .filter(|entry| {
                    if query.is_empty() {
                        return true;
                    }
                    entry.name.to_lowercase().contains(&query)
                        || entry.detail.to_lowercase().contains(&query)
                        || entry.main_pid.to_string().contains(&query)
                })
                .cloned()
                .collect();
            (snap.summary.clone(), filtered, st.selected_key.clone())
        };

        self.cpu_value.set_text(&format_cpu(summary.cpu_percent));
        self.cpu_bar.set_meter((summary.cpu_percent as f64 / 100.0).clamp(0.0, 1.0));

        let mem_ratio = if summary.mem_total_kb > 0 {
            (summary.mem_used_kb as f64 / summary.mem_total_kb as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.mem_value.set_text(&format!(
            "{} / {}",
            format_memory(summary.mem_used_kb),
            format_memory(summary.mem_total_kb)
        ));
        self.mem_bar.set_meter(mem_ratio);

        {
            let st = self.state.borrow();
            sort_entries(&mut entries, st.sort_by, st.sort_asc);
        }

        // Update selected entry reference if still present.
        let mut matched_selected: Option<TaskEntry> = None;
        if let Some(ref key) = selected_key {
            matched_selected = entries.iter().find(|e| &e.key == key).cloned();
        }
        {
            let mut st = self.state.borrow_mut();
            if matched_selected.is_none() && st.selected_key.is_some() {
                st.selected_key = None;
            }
            st.selected_entry = matched_selected.clone();
        }

        for old in self.rows.take() {
            self.list_box.take_out(&old);
        }

        if entries.is_empty() {
            let empty = gtk::label(if self.state.borrow().filter.trim().is_empty() {
                "No open apps found."
            } else {
                "No matching apps or processes."
            })
            .class("tasks-empty");
            self.list_box.clone().with(&empty);
            self.rows.borrow_mut().push(empty);
        } else {
            let mut built = Vec::with_capacity(entries.len());
            for entry in entries {
                let is_selected = selected_key.as_deref() == Some(entry.key.as_str());
                let name_label = gtk::label(&entry.name).class("tasks-row-name").cut_off();
                let mut left_top = gtk::row(8).with(&name_label);
                if !entry.state_hint.is_empty() {
                    left_top = left_top.with(&gtk::label(entry.state_hint).class("tasks-row-badge"));
                }
                let detail_label = gtk::label(&entry.detail).class("tasks-row-detail").cut_off();
                let left = gtk::column(2).hexpand().with(&left_top).with(&detail_label);

                let cpu_lbl = gtk::label(&format_cpu(entry.cpu_percent))
                    .class("tasks-metric")
                    .halign(Align::End);
                let mem_lbl = gtk::label(&format_memory(entry.mem_kb))
                    .class("tasks-metric")
                    .halign(Align::End);

                let content = gtk::row(12)
                    .valign(Align::Center)
                    .with(&left)
                    .with(&cpu_lbl)
                    .with(&mem_lbl);

                let row_btn = gtk::button_with(&content)
                    .class("tasks-row")
                    .hexpand();
                row_btn.set_class("selected", is_selected);

                let weak = Rc::downgrade(self);
                let picked = entry.clone();
                row_btn.on("clicked", move |_| {
                    if let Some(ui) = weak.upgrade() {
                        {
                            let mut st = ui.state.borrow_mut();
                            st.selected_key = Some(picked.key.clone());
                            st.selected_entry = Some(picked.clone());
                            st.status_override = None;
                        }
                        ui.render();
                    }
                    false
                });

                self.list_box.clone().with(&row_btn);
                built.push(row_btn);
            }
            *self.rows.borrow_mut() = built;
        }

        self.update_action_bar();
    }

    fn update_action_bar(&self) {
        let st = self.state.borrow();
        if let Some(ref msg) = st.status_override {
            self.status.set_text(msg);
        } else if let Some(ref entry) = st.selected_entry {
            if entry.is_protected {
                self.status
                    .set_text(&format!("{} is a protected system process.", entry.name));
            } else if entry.pids.len() > 1 {
                self.status
                    .set_text(&format!("Selected: {} ({} processes)", entry.name, entry.pids.len()));
            } else {
                self.status
                    .set_text(&format!("Selected: {} (PID {})", entry.name, entry.main_pid));
            }
        } else {
            self.status.set_text("Select an app to end or force quit it.");
        }

        let can_stop = st
            .selected_entry
            .as_ref()
            .is_some_and(|entry| !entry.is_protected && entry.is_mine);
        self.btn_end.enable(can_stop);
        self.btn_force.enable(can_stop);
    }

    fn stop_selected(self: &Rc<Self>, signal: Signal) {
        let entry = {
            let st = self.state.borrow();
            st.selected_entry.clone()
        };
        let Some(entry) = entry else {
            return;
        };
        if entry.is_protected || !entry.is_mine {
            self.state.borrow_mut().status_override = Some(format!("Cannot stop {}.", entry.name));
            self.update_action_bar();
            return;
        }

        let (count, err) = stop_pids(&entry.pids, signal);
        let msg = match (signal, err) {
            (_, Some(reason)) => format!("Could not stop {}: {}", entry.name, reason),
            (Signal::End, None) if count > 1 => {
                format!("Asked {} ({count} processes) to close.", entry.name)
            }
            (Signal::End, None) => format!("Asked {} to close.", entry.name),
            (Signal::Force, None) if count > 1 => {
                format!("Force quit {} ({count} processes).", entry.name)
            }
            (Signal::Force, None) => format!("Force quit {}.", entry.name),
        };
        {
            let mut st = self.state.borrow_mut();
            st.status_override = Some(msg);
            if signal == Signal::Force {
                st.selected_key = None;
                st.selected_entry = None;
            }
        }
        self.update_action_bar();
        let ui = Rc::downgrade(self);
        gtk::once_after(350, move || {
            if let Some(ui) = ui.upgrade() {
                ui.refresh();
            }
        });
    }

    fn set_tab(self: &Rc<Self>, show_all: bool) {
        if self.refreshing_tabs.replace(true) {
            return;
        }
        self.tab_apps.turn(!show_all);
        self.tab_all.turn(show_all);
        self.refreshing_tabs.set(false);
        {
            let mut st = self.state.borrow_mut();
            if st.show_all != show_all {
                st.show_all = show_all;
                st.selected_key = None;
                st.selected_entry = None;
                st.status_override = None;
            }
        }
        self.render();
    }

    fn set_sort(self: &Rc<Self>, sort_by: SortBy) {
        if self.refreshing_tabs.replace(true) {
            return;
        }
        {
            let mut st = self.state.borrow_mut();
            if st.sort_by == sort_by {
                st.sort_asc = !st.sort_asc;
            } else {
                st.sort_by = sort_by;
                st.sort_asc = sort_by == SortBy::Name;
            }
        }
        let current = self.state.borrow().sort_by;
        self.sort_name.turn(current == SortBy::Name);
        self.sort_cpu.turn(current == SortBy::Cpu);
        self.sort_mem.turn(current == SortBy::Memory);
        self.refreshing_tabs.set(false);
        self.render();
    }
}

fn main() {
    let Some(listener) = app::only_one(ID, &[]) else {
        return;
    };
    gtk::app::name_program(ID);
    if !gtk::start() {
        eprintln!("ashlar-tasks: there is no screen to draw on.");
        std::process::exit(1);
    }
    app::follow_theme();
    gtk::Style::new(810).load(include_str!("tasks.css"));

    let main_window = window::window("Task Manager", 760, 620).size(360, 420);

    let cpu_value = gtk::label("0%").class("tasks-stat-value").halign(Align::End);
    let cpu_bar = gtk::progress_bar().hexpand();
    let cpu_card = gtk::column(6)
        .class("tasks-stat")
        .hexpand()
        .with(
            &gtk::row(8)
                .with(&gtk::label("CPU").class("tasks-stat-label").hexpand().left())
                .with(&cpu_value),
        )
        .with(&cpu_bar);

    let mem_value = gtk::label("—").class("tasks-stat-value").halign(Align::End);
    let mem_bar = gtk::progress_bar().hexpand();
    let mem_card = gtk::column(6)
        .class("tasks-stat")
        .hexpand()
        .with(
            &gtk::row(8)
                .with(&gtk::label("Memory").class("tasks-stat-label").hexpand().left())
                .with(&mem_value),
        )
        .with(&mem_bar);

    let stats = gtk::row(10).with(&cpu_card).with(&mem_card);

    let tab_apps = gtk::toggle_button("Apps").class("tasks-tab");
    tab_apps.turn(true);
    let tab_all = gtk::toggle_button("All Processes").class("tasks-tab");
    let tabs = gtk::row(6).with(&tab_apps).with(&tab_all);

    let search = gtk::search_field("Filter by name or PID…").hexpand();
    let toolbar = gtk::row(10).valign(Align::Center).with(&tabs).with(&search);

    let sort_name = gtk::toggle_button("Name").class("tasks-sort");
    let sort_cpu = gtk::toggle_button("CPU").class("tasks-sort");
    let sort_mem = gtk::toggle_button("Memory").class("tasks-sort");
    sort_mem.turn(true);
    let sort_row = gtk::row(6)
        .with(&gtk::label("Sort:").class("tasks-stat-label").valign(Align::Center))
        .with(&sort_name)
        .with(&sort_cpu)
        .with(&sort_mem);

    let col_header = gtk::row(12)
        .class("tasks-col-header")
        .with(&gtk::label("App / Process").hexpand().left())
        .with(&gtk::label("CPU").class("tasks-metric").halign(Align::End))
        .with(&gtk::label("Memory").class("tasks-metric").halign(Align::End));

    let list_box = gtk::column(2).margins(4, 4, 4);
    let list_scroll = gtk::scroller(&list_box, false).vexpand();
    let list_frame = gtk::column(0)
        .class("tasks-list-frame")
        .vexpand()
        .with(&col_header)
        .with(&list_scroll);

    let status = gtk::label("Select an app to end or force quit it.")
        .class("tasks-status")
        .hexpand()
        .cut_off();
    let btn_end = gtk::button("End").class("tasks-btn-end");
    btn_end.enable(false);
    let btn_force = gtk::button("Force Quit").class("tasks-btn-force");
    btn_force.enable(false);
    let action_bar = gtk::row(8)
        .class("tasks-action-bar")
        .valign(Align::Center)
        .with(&status)
        .with(&btn_end)
        .with(&btn_force);

    let body = gtk::column(10)
        .class("tasks-root")
        .vexpand()
        .with(&stats)
        .with(&toolbar)
        .with(&sort_row)
        .with(&list_frame)
        .with(&action_bar);

    let refresh_btn = gtk::button("Refresh");
    let header = window::header_bar(&gtk::label("Task Manager").class("heading"));
    header.at_end(&refresh_btn);

    main_window.set_content(&gtk::column(0).with(&header).with(&body));

    let ui = Rc::new(Ui {
        cpu_value,
        cpu_bar,
        mem_value,
        mem_bar,
        tab_apps: tab_apps.clone(),
        tab_all: tab_all.clone(),
        sort_name: sort_name.clone(),
        sort_cpu: sort_cpu.clone(),
        sort_mem: sort_mem.clone(),
        list_box,
        rows: RefCell::new(Vec::new()),
        status,
        btn_end: btn_end.clone(),
        btn_force: btn_force.clone(),
        refreshing_tabs: Cell::new(false),
        state: RefCell::new(State {
            monitor: Monitor::new(),
            latest: None,
            show_all: false,
            sort_by: SortBy::Memory,
            sort_asc: false,
            filter: String::new(),
            selected_key: None,
            selected_entry: None,
            busy_sampling: false,
            status_override: None,
        }),
    });

    let u = Rc::downgrade(&ui);
    refresh_btn.on("clicked", move |_| {
        if let Some(ui) = u.upgrade() {
            ui.refresh();
        }
        false
    });

    let u = Rc::downgrade(&ui);
    tab_apps.on("toggled", move |_| {
        if let Some(ui) = u.upgrade() {
            ui.set_tab(false);
        }
        false
    });

    let u = Rc::downgrade(&ui);
    tab_all.on("toggled", move |_| {
        if let Some(ui) = u.upgrade() {
            ui.set_tab(true);
        }
        false
    });

    let u = Rc::downgrade(&ui);
    sort_name.on("toggled", move |_| {
        if let Some(ui) = u.upgrade() {
            ui.set_sort(SortBy::Name);
        }
        false
    });

    let u = Rc::downgrade(&ui);
    sort_cpu.on("toggled", move |_| {
        if let Some(ui) = u.upgrade() {
            ui.set_sort(SortBy::Cpu);
        }
        false
    });

    let u = Rc::downgrade(&ui);
    sort_mem.on("toggled", move |_| {
        if let Some(ui) = u.upgrade() {
            ui.set_sort(SortBy::Memory);
        }
        false
    });

    let u = Rc::downgrade(&ui);
    let search_ref = search.clone();
    search.on("search-changed", move |_| {
        if let Some(ui) = u.upgrade() {
            ui.state.borrow_mut().filter = search_ref.typed();
            ui.render();
        }
        false
    });

    let u = Rc::downgrade(&ui);
    btn_end.on("clicked", move |_| {
        if let Some(ui) = u.upgrade() {
            ui.stop_selected(Signal::End);
        }
        false
    });

    let u = Rc::downgrade(&ui);
    btn_force.on("clicked", move |_| {
        if let Some(ui) = u.upgrade() {
            ui.stop_selected(Signal::Force);
        }
        false
    });

    let keys = gtk::key_controller();
    let u = Rc::downgrade(&ui);
    let search_focus = search;
    keys.on("key-pressed", move |args| {
        let Some(ui) = u.upgrade() else {
            return false;
        };
        let keyval = args.first().map_or(0, |v| v.int() as u32);
        let mods = args.get(2).map_or(0, |v| v.int() as u32);
        let ctrl = mods & 4 != 0;
        let shift = mods & 1 != 0;
        match keyval {
            // Ctrl+F -> focus search
            0x0066 | 0x0046 if ctrl => {
                search_focus.focus();
                true
            }
            // Ctrl+R or F5 -> refresh
            0x0072 | 0x0052 if ctrl => {
                ui.refresh();
                true
            }
            0xffc2 => {
                ui.refresh();
                true
            }
            // Shift+Delete -> Force Quit, Delete -> End
            0xffff if shift => {
                ui.stop_selected(Signal::Force);
                true
            }
            0xffff => {
                ui.stop_selected(Signal::End);
                true
            }
            // Escape -> clear filter or selection
            0xff1b => {
                if !search_focus.typed().is_empty() {
                    search_focus.type_in("");
                } else {
                    let mut st = ui.state.borrow_mut();
                    st.selected_key = None;
                    st.selected_entry = None;
                    st.status_override = None;
                    drop(st);
                    ui.render();
                }
                true
            }
            _ => false,
        }
    });
    main_window.add_controller(keys);

    // Initial sample, then refresh every 2 seconds.
    ui.refresh();
    let u = Rc::downgrade(&ui);
    gtk::every(2000, move || {
        let Some(ui) = u.upgrade() else {
            return false;
        };
        ui.refresh();
        true
    });

    app::ends_with(&main_window);
    main_window.fills_upright_screen();
    main_window.present();
    app::when_asked(listener, move |_| {
        app::show(&main_window);
        app::bring_forward(ID);
    });
    let _ = tasks::format_memory(0); // keep module reference explicit
    gtk::run_main_loop();
}
