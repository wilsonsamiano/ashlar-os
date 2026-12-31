//! The Wi-Fi list in the menu of the taskbar and in Settings: connect, enter a password, disconnect, turn Wi-Fi off

use crate::gtk::{self, Align, Object, Screen};
use ashlar_native::network::{self, Nearby, Wifi, nmcli};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

#[derive(Clone, Copy, PartialEq)]
enum State {
    /// As the network was found
    Found,
    Busy,
    Failed,
}

/// One network, with the password or the Disconnect button folded in below it
struct Row {
    wifi: RefCell<Wifi>,
    state: Cell<State>,
    widget: Object,
    signal: Object,
    text: Object,
    spinner: Object,
    mark: Object,
    password: Object,
    ask: Object,
    leave: Object,
}

pub struct WifiPanel {
    me: Weak<WifiPanel>,
    pub widget: Object,
    summary: Object,
    power: Object,
    search: Object,
    list: Object,
    rows: RefCell<Vec<Rc<Row>>>,
    saved: RefCell<Vec<String>>,
    /// Connecting or disconnecting
    busy: Cell<bool>,
    searching: Cell<bool>,
    turned_on: Cell<bool>,
    turning: Cell<bool>,
    on_change: Box<dyn Fn()>,
}

impl Screen for WifiPanel {
    fn me(&self) -> &Weak<WifiPanel> {
        &self.me
    }
}

impl WifiPanel {
    /// `on_change` is called when the tablet may be on another network now. The list scrolls when it is higher than
    /// `most`; without that it is as high as it needs, for a page that scrolls as a whole.
    pub fn new(most: Option<i32>, on_change: impl Fn() + 'static) -> Rc<WifiPanel> {
        let list = gtk::column(6);
        let panel = Rc::new_cyclic(|me| WifiPanel {
            me: me.clone(),
            widget: gtk::column(8),
            summary: gtk::label("Looking for networks…").class("wifi-now").left().wrapped().hexpand().says(),
            power: gtk::switch(true).tooltip("Turn Wi-Fi on or off"),
            search: gtk::button("↻").valign(Align::Center).tooltip("Rescan Wi-Fi networks"),
            list,
            rows: RefCell::default(),
            saved: RefCell::default(),
            busy: Cell::new(false),
            searching: Cell::new(false),
            turned_on: Cell::new(true),
            turning: Cell::new(false),
            on_change: Box::new(on_change),
        });
        let top = gtk::row(8).with(&panel.summary).with(&panel.power).with(&panel.search);
        let scroller = most.map(|most| gtk::list_scroller(&panel.list, most));
        panel.widget.clone().with(&top).with(scroller.as_ref().unwrap_or(&panel.list));
        if let Some(scroller) = scroller {
            // The on-screen keyboard takes some of the height, and must not hide what is typed.
            scroller.on_new_height(panel.handler(|panel, _| panel.later(1, WifiPanel::show_question)));
        }
        panel.on_click(&panel.search, |panel| panel.refresh(true));
        panel.power.on("notify::active", panel.handler(|panel, _| panel.turn(panel.power.is_switched_on())));
        panel.refresh(true);
        panel.every(6000, |panel| panel.refresh(false));
        panel
    }

    fn turn(&self, on: bool) {
        if self.turned_on.replace(on) == on {
            return; // It was not a finger that turned the switch, but `show`.
        }
        self.summary.set_text(if on { "Turning Wi-Fi on…" } else { "Turning Wi-Fi off…" });
        self.power.enable(false);
        self.turning.set(true);
        let work = move || drop(nmcli(10, &["radio", "wifi", if on { "on" } else { "off" }]));
        self.work(work, move |panel, ()| {
            panel.power.enable(true);
            panel.turning.set(false);
            panel.later(if on { 700 } else { 1 }, move |panel| panel.refresh(on));
            (panel.on_change)();
        });
    }

    fn refresh(&self, search: bool) {
        if !self.busy.get() {
            self.read(search);
        }
    }

    /// Reads the list again after a change, so that every row is right.
    fn after_change(&self) {
        if self.searching.get() {
            self.later(500, WifiPanel::after_change);
        } else {
            self.busy.set(false);
            self.read(false);
        }
    }

    fn read(&self, search: bool) {
        if self.searching.replace(true) {
            return;
        }
        self.search.enable(false);
        self.work(move || network::nearby(search), |panel, nearby| {
            panel.searching.set(false);
            panel.search.enable(true);
            if panel.turning.get() {
                return; // This is how it was before.
            }
            if panel.power.is_switched_on() != nearby.turned_on {
                panel.turned_on.set(nearby.turned_on);
                panel.power.switch_to(nearby.turned_on);
            }
            if !panel.busy.get() {
                panel.show(nearby);
                (panel.on_change)();
            }
        });
    }

    fn show(&self, nearby: Nearby) {
        self.saved.replace(nearby.saved);
        let worked = nearby.networks.is_some();
        let networks = nearby.networks.unwrap_or_default();
        let connected = networks.iter().find(|wifi| wifi.connected);
        self.summary.set_text(&match connected {
            _ if !nearby.turned_on => "Wi-Fi is turned off".into(),
            Some(wifi) => format!("✓ Connected to {}", wifi.name),
            None if !networks.is_empty() => "Not connected. Tap your network.".into(),
            None if worked => "No networks found yet.".into(),
            None => "Wi-Fi is off or not available.".into(),
        });

        let rows = self.rows.borrow().clone();
        // The rows stay where they are while a password is typed, or something went wrong.
        let in_use = |row: &Rc<Row>| row.ask.is_unfolded() || row.state.get() == State::Failed;
        let same = rows.iter().map(|row| row.wifi.borrow().name.clone()).eq(networks.iter().map(|wifi| wifi.name.clone()));
        if same || (nearby.turned_on && rows.iter().any(in_use)) {
            for row in &rows {
                if let Some(wifi) = networks.iter().find(|wifi| wifi.name == row.wifi.borrow().name) {
                    row.wifi.replace(wifi.clone());
                }
                let state = if row.wifi.borrow().connected { State::Found } else { row.state.get() };
                if state == State::Found {
                    self.show_state(row, state, "");
                }
            }
            return;
        }
        let opened = rows.iter().find(|row| row.leave.is_unfolded()).map(|row| row.wifi.borrow().name.clone());
        for row in self.rows.take() {
            self.list.take_out(&row.widget);
        }
        for wifi in networks {
            let row = self.row(wifi);
            self.list.clone().with(&row.widget);
            let wifi = row.wifi.borrow().clone();
            row.leave.unfold(wifi.connected && opened.as_ref() == Some(&wifi.name));
            self.rows.borrow_mut().push(row);
        }
    }

    fn row(&self, wifi: Wifi) -> Rc<Row> {
        let row = Rc::new(Row {
            state: Cell::new(State::Found),
            widget: gtk::column(0).class("wifi-net"),
            signal: gtk::icon_or(wifi.icon(), 18, "").valign(Align::Center),
            text: gtk::label("").class("wifi-state").left().wrapped(),
            spinner: gtk::wait_bar().class("short").valign(Align::Center),
            mark: gtk::label("").class("wifi-name").valign(Align::Center),
            password: gtk::password_field(&format!("Password for {}", wifi.name)).hexpand(),
            ask: gtk::folded(),
            leave: gtk::folded(),
            wifi: RefCell::new(wifi.clone()),
        });
        let name = gtk::label(&wifi.name).class("wifi-name").cut_off();
        let words = gtk::column(1).valign(Align::Center).hexpand().with(&name).with(&row.text);
        let mut line = gtk::row(10).with(&row.signal).with(&words);
        if wifi.secure {
            let lock = gtk::icon_or("system-lock-screen-symbolic", 13, "").valign(Align::Center);
            lock.set_opacity(0.7);
            line = line.with(&lock.tooltip("Secured network"));
        }
        let line = gtk::button_with(&line.with(&row.spinner).with(&row.mark));
        self.on_row(&line, "clicked", &row, WifiPanel::tapped);

        let join = gtk::button("Connect").class("suggested-action");
        self.on_row(&join, "clicked", &row, WifiPanel::join_with_password);
        self.on_row(&row.password, "activate", &row, WifiPanel::join_with_password);
        row.ask.set_folded(&gtk::row(8).class("wifi-more").with(&row.password).with(&join));
        let leave = gtk::button("Disconnect").class("ends");
        self.on_row(&leave, "clicked", &row, WifiPanel::disconnect);
        row.leave.set_folded(&gtk::row(0).class("wifi-more").with(&leave));
        row.widget.clone().with(&line).with(&row.ask).with(&row.leave);
        self.show_state(&row, State::Found, "");
        row
    }

    fn on_row(&self, widget: &Object, signal: &str, row: &Rc<Row>, call: fn(&WifiPanel, &Rc<Row>)) {
        let row = Rc::downgrade(row);
        widget.on(signal, self.handler(move |panel, _| {
            if let Some(row) = row.upgrade() {
                call(panel, &row);
            }
        }));
    }

    fn show_state(&self, row: &Row, state: State, text: &str) {
        let wifi = row.wifi.borrow();
        row.state.set(state);
        row.signal.set_icon(wifi.icon());
        let online = state == State::Found && wifi.connected;
        let found = || match () {
            () if online => "Connected".into(),
            () if self.saved.borrow().contains(&wifi.name) => format!("{}, saved", wifi.strength()),
            () => format!("{}, {}", wifi.strength(), if wifi.secure { "needs a password" } else { "open" }),
        };
        row.text.set_text(&if state == State::Found { found() } else { text.into() });
        row.widget.set_class("online", online);
        row.widget.set_class("busy", state == State::Busy);
        row.widget.set_class("failed", state == State::Failed);
        row.spinner.show(state == State::Busy);
        row.spinner.spin(state == State::Busy);
        row.mark.set_text(if online { "✓" } else if state == State::Failed { "✕" } else { "" });
    }

    /// Closes what is open in the list, except for one row.
    fn fold_all(&self, but: Option<&Rc<Row>>) {
        for row in self.rows.borrow().iter() {
            if !but.is_some_and(|but| Rc::ptr_eq(but, row)) {
                row.ask.unfold(false);
                row.password.clear_typed();
                if row.state.get() == State::Failed {
                    self.show_state(row, State::Found, "");
                }
            }
            row.leave.unfold(false);
        }
    }

    fn tapped(&self, row: &Rc<Row>) {
        if self.busy.get() {
            return;
        }
        let wifi = row.wifi.borrow().clone();
        let is_saved = self.saved.borrow().contains(&wifi.name);
        if wifi.connected {
            let open = row.leave.is_unfolded();
            self.fold_all(None);
            row.leave.unfold(!open);
        } else if row.ask.is_unfolded() {
            self.fold_all(None);
        } else if wifi.secure && (!is_saved || row.state.get() == State::Failed) {
            self.ask_password(row);
        } else {
            self.join(row, String::new());
        }
    }

    fn ask_password(&self, row: &Rc<Row>) {
        self.fold_all(Some(row));
        row.ask.unfold(true);
        row.password.focus();
    }

    fn show_question(&self) {
        if let Some(row) = self.rows.borrow().iter().find(|row| row.ask.is_unfolded()) {
            row.widget.scroll_into_view();
        }
    }

    fn join_with_password(&self, row: &Rc<Row>) {
        let password = row.password.typed();
        if password.is_empty() { row.password.focus() } else { self.join(row, password) }
    }

    fn join(&self, row: &Rc<Row>, password: String) {
        if self.busy.replace(true) {
            return;
        }
        self.fold_all(Some(row));
        row.ask.unfold(false);
        self.show_state(row, State::Busy, "Connecting…");
        let name = row.wifi.borrow().name.clone();
        let is_saved = self.saved.borrow().contains(&name);
        self.summary.set_text(&format!("Connecting to {name}…"));
        let (row, gave_password) = (row.clone(), !password.is_empty());
        self.work(move || network::connect(&name, &password, is_saved), move |panel, result| {
            let name = row.wifi.borrow().name.clone();
            match result {
                Ok(_) => {
                    row.password.clear_typed();
                    row.wifi.borrow_mut().connected = true;
                    panel.show_state(&row, State::Found, "");
                    panel.summary.set_text(&format!("✓ Connected to {name}"));
                    panel.after_change();
                }
                Err(error) => {
                    panel.busy.set(false);
                    let (why, ask) = network::explain(&error, gave_password);
                    panel.show_state(&row, State::Failed, why);
                    panel.summary.set_text(&format!("Not connected to {name}"));
                    if ask {
                        panel.ask_password(&row);
                    }
                }
            }
        });
    }

    fn disconnect(&self, row: &Rc<Row>) {
        if self.busy.replace(true) {
            return;
        }
        row.leave.unfold(false);
        self.show_state(row, State::Busy, "Disconnecting…");
        let name = row.wifi.borrow().name.clone();
        let row = row.clone();
        self.work(move || drop(nmcli(20, &["connection", "down", "id", &name])), move |panel, ()| {
            row.state.set(State::Found);
            panel.after_change();
        });
    }
}
