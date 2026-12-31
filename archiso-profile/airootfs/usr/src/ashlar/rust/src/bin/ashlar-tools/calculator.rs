//! The window of Calculator: the keys, and next to them (or above, in an upright window) the graphs

use crate::app;
use crate::gtk::app::{Pen, copy, drawing};
use crate::gtk::{self, Align, Object, Screen, Touch};
use ashlar_native::calc::{Calculator, Formula, PLOTS, USUAL, curve, ticks, written};
use ashlar_native::home;
use ashlar_native::json::Json;
use ashlar_native::settings::is_night;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

const ID: &str = "com.ashlar.Calculator";
/// The same as in tools.css
const COLORS: [[f64; 3]; PLOTS] = [[0.34, 0.68, 0.91], [0.93, 0.50, 0.47], [0.41, 0.75, 0.48], [0.85, 0.70, 0.29]];
const ROW: f64 = 34.0;
const STEPS: [f64; 7] = [0.01, 0.1, 0.5, 1.0, 5.0, 10.0, 100.0];

/// What is written on a key and what it types, then the same for after "2nd", and how it looks. Those that type
/// nothing are dealt with in `press`.
type Key = (&'static str, &'static str, &'static str, &'static str, &'static str);
const KEYS: [[Key; 5]; 7] = [
    [("2nd", "", "2nd", "", "util"), ("rad", "", "rad", "", "util"), ("AC", "", "AC", "", "util"), ("◀", "", "▶", "", "util"), ("⌫", "", "⌫", "", "util")],
    [("sin", "sin(", "sin⁻¹", "asin(", "fn"), ("cos", "cos(", "cos⁻¹", "acos(", "fn"), ("tan", "tan(", "tan⁻¹", "atan(", "fn"), ("ln", "ln(", "eˣ", "e^(", "fn"), ("log", "log(", "10ˣ", "10^(", "fn")],
    [("(", "(", "|x|", "abs(", "fn"), (")", ")", "n!", "!", "fn"), ("xʸ", "^", "√", "√(", "fn"), ("x²", "²", "x³", "³", "fn"), ("x", "x", "¹⁄ₓ", "^(−1)", "fn")],
    [("7", "7", "7", "7", "num"), ("8", "8", "8", "8", "num"), ("9", "9", "9", "9", "num"), ("÷", "÷", "÷", "÷", "op"), ("π", "π", "e", "e", "fn")],
    [("4", "4", "4", "4", "num"), ("5", "5", "5", "5", "num"), ("6", "6", "6", "6", "num"), ("×", "×", "×", "×", "op"), ("%", "%", "%", "%", "fn")],
    [("1", "1", "1", "1", "num"), ("2", "2", "2", "2", "num"), ("3", "3", "3", "3", "num"), ("−", "−", "−", "−", "op"), ("ans", "ans", "ans", "ans", "fn")],
    [("0", "0", "0", "0", "num"), (".", ".", ".", ".", "num"), ("±", "", "±", "", "num"), ("+", "+", "+", "+", "op"), ("=", "", "=", "", "eq")],
];

fn file() -> PathBuf {
    home(".local/share/ashlar-calculator.json")
}

struct Window {
    me: Weak<Window>,
    all: RefCell<Calculator>,
    formulas: RefCell<[Option<Formula>; PLOTS]>,
    second: Cell<bool>,
    /// What is below each other when the window is higher than wide
    halves: Object,
    left: Object,
    graph_side: Object,
    pages: Object,
    keys_page: Object,
    past_page: Object,
    past: Object,
    past_rows: RefCell<Vec<Object>>,
    before: Object,
    typed: Object,
    result: Object,
    keys: Vec<(Object, Key)>,
    plots: Vec<Object>,
    plot_texts: Vec<Object>,
    graph: Object,
    graph_button: Object,
    past_button: Object,
    table_button: Object,
    /// How large the graph is
    size: Cell<(f64, f64)>,
    /// The x that was tapped, to read the values there
    traced: Cell<Option<f64>>,
    /// The first x of the table, and which step is between two
    table: Cell<(f64, usize)>,
    /// Each finger on the graph and where it is, and how far they moved altogether
    fingers: RefCell<Vec<(usize, (f64, f64))>>,
    way: Cell<f64>,
    mouse: Cell<(f64, f64)>,
}

impl Screen for Window {
    fn me(&self) -> &Weak<Self> {
        &self.me
    }
}

impl Window {
    fn new() -> Rc<Window> {
        let saved = std::fs::read_to_string(file()).ok().and_then(|text| Json::parse(&text)).unwrap_or(Json::Null);
        Rc::new_cyclic(|me: &Weak<Window>| {
            let mut keys = Vec::new();
            let board = KEYS.iter().fold(gtk::column(6).even().class("keys").vexpand(), |board, line| {
                board.with(&line.iter().fold(gtk::row(6).even(), |row, key| {
                    let button = gtk::button(key.0).class(key.4).hexpand().never_focused();
                    keys.push((button.clone(), *key));
                    row.with(&button)
                }))
            });
            let past = gtk::column(6).class("past");
            let drawn = me.clone();
            let plot_texts: Vec<Object> = (0..PLOTS).map(|_| gtk::label("").cut_off()).collect();
            let name = |i: usize| gtk::label(&format!("Y{}", i + 1)).class(&format!("plot-{i}"));
            Window {
                me: me.clone(),
                all: RefCell::new(Calculator::load(&saved)),
                formulas: RefCell::default(),
                second: Cell::new(false),
                halves: gtk::row(10).even().margins(10, 10, 10),
                left: gtk::column(8).hexpand().vexpand(),
                graph_side: gtk::column(8).hexpand().vexpand(),
                pages: gtk::stack(120).vexpand(),
                keys_page: board,
                past_page: gtk::column_scroller(&past).vexpand(),
                past,
                past_rows: RefCell::default(),
                before: gtk::button("").class("before").halign(Align::End).never_focused(),
                typed: gtk::label("").class("typed").halign(Align::End).wrapped().lines_at_most(2),
                result: gtk::label("").class("result").halign(Align::End).wrapped().lines_at_most(2),
                keys,
                plots: plot_texts.iter().enumerate().map(|(i, text)| gtk::button_with(&gtk::row(6).with(&name(i)).with(text)).hexpand().never_focused()).collect(),
                plot_texts,
                graph: drawing(move |pen, width, height| {
                    if let Some(window) = drawn.upgrade() {
                        window.draw(pen, width, height);
                    }
                }).class("graph").hexpand().vexpand().size(-1, 120),
                graph_button: gtk::toggle_button("Graph").never_focused(),
                past_button: gtk::toggle_button("History").never_focused(),
                table_button: gtk::toggle_button("Table").never_focused(),
                size: Cell::new((1.0, 1.0)),
                traced: Cell::new(None),
                table: Cell::new((-5.0, 3)),
                fingers: RefCell::default(),
                way: Cell::new(0.0),
                mouse: Cell::default(),
            }
        })
    }

    /// Puts everything together, and answers with what goes into the window.
    fn build(&self) -> Object {
        let display = gtk::column(2).class("display").with(&self.before).with(&self.typed).with(&self.result);
        self.pages.add_page(&self.keys_page);
        self.pages.add_page(&self.past_page);
        let _ = self.left.clone().with(&display).with(&self.pages);
        let plots = self.plots.chunks(2).fold(gtk::column(6).class("plots"), |all, two| all.with(&gtk::row(6).even().with(&two[0]).with(&two[1])));
        let tool = |text: &str, about: &str| gtk::button(text).hexpand().never_focused().tooltip(about);
        let (less, more, usual) = (tool("−", "Shows more of the plane"), tool("+", "Shows less of the plane, larger"), tool("Reset", "From −10 to 10"));
        let tools = gtk::row(6).class("graph-tools").with(&less).with(&more).with(&usual).with(&self.table_button.clone().hexpand());
        let _ = self.graph_side.clone().with(&plots).with(&self.graph).with(&tools);
        let _ = self.halves.clone().with(&self.graph_side).with(&self.left);

        for (button, key) in &self.keys {
            let key = *key;
            self.on_click(button, move |window| window.press(&key));
        }
        for (i, plot) in self.plots.iter().enumerate() {
            self.on_click(plot, move |window| {
                let again = window.all.borrow().plot == Some(i);
                window.all.borrow_mut().edit((!again).then_some(i));
                window.past_button.turn(false);
                window.show();
            });
        }
        self.on_click(&less, |window| window.zoom(1.5));
        self.on_click(&more, |window| window.zoom(1.0 / 1.5));
        self.on_click(&usual, |window| {
            window.all.borrow_mut().view = USUAL;
            window.table.set((-5.0, 3));
            window.traced.set(None);
            window.graph.redraw();
        });
        self.on_click(&self.before, |window| {
            let last = window.all.borrow().history.last().map(|(typed, _)| typed.clone());
            window.bring_back(last);
        });
        self.table_button.on("toggled", self.handler(|window, _| window.graph.redraw()));
        self.past_button.on("toggled", self.handler(|window, _| {
            let on = window.past_button.is_on();
            if on {
                window.show_past();
            }
            window.pages.show_page(if on { &window.past_page } else { &window.keys_page });
        }));
        self.graph_button.on("toggled", self.handler(|window, _| {
            let on = window.graph_button.is_on();
            window.graph_side.show(on);
            if !on {
                window.all.borrow_mut().edit(None);
                window.show();
            }
        }));
        self.graph_side.show(false);
        self.graph.on("resize", self.handler(|window, values| window.size.set((f64::from(values[1].int()).max(1.0), f64::from(values[2].int()).max(1.0)))));

        // An empty area below everything tells the size of the window.
        let room = gtk::app::area();
        room.on("resize", self.handler(|window, values| {
            let (width, height) = (values[1].int(), values[2].int());
            // Not while GTK is giving everything its place
            window.later(1, move |window| {
                window.halves.set_across(width >= height);
                // Beside another window there is less room, and the keys need theirs.
                window.halves.set_even(width >= height || height > 1000);
            });
        }));
        let whole = gtk::overlay(&room);
        whole.add_overlay(&self.halves);
        whole
    }

    /// Fingers and the mouse on the graph
    fn listen(&self, window: &Object) {
        let (me, whole) = (self.me.clone(), window.clone());
        gtk::on_touch(&self.graph, move |touch, finger, at| {
            if let Some(window) = me.upgrade() {
                window.touched(touch, finger, window.graph.from_window(&whole, at));
            }
        });
        let mouse = gtk::drag_gesture();
        mouse.on("drag-begin", self.handler(|window, _| {
            window.mouse.set((0.0, 0.0));
            window.way.set(0.0);
        }));
        mouse.on("drag-update", self.handler(|window, values| {
            if !values[0].object().is_finger() {
                let now = (values[1].double(), values[2].double());
                let before = window.mouse.replace(now);
                window.pull(now.0 - before.0, now.1 - before.1);
            }
        }));
        self.graph.add_controller(mouse);
        let click = gtk::click_gesture();
        click.on("released", self.handler(|window, values| {
            if !values[0].object().is_finger() && window.way.get() < 6.0 {
                window.trace(values[2].double());
            }
        }));
        self.graph.add_controller(click);
        let wheel = gtk::scroll_controller();
        wheel.on("scroll", self.handler(|window, values| {
            let steps = values[2].double();
            if window.table_button.is_on() { window.pull(0.0, -steps * ROW) } else { window.zoom(1.15_f64.powf(steps)) }
        }));
        self.graph.add_controller(wheel);

        let keys = gtk::key_controller();
        let me = self.me.clone();
        keys.on("key-pressed", move |values| me.upgrade().is_some_and(|window| window.typed_key(values[1].uint())));
        window.add_controller(keys);
        // It closes right after this, and the others are asked, too.
        let me = self.me.clone();
        window.on("close-request", move |_| {
            if let Some(window) = me.upgrade() {
                window.save();
            }
            false
        });
    }

    fn save(&self) {
        let (file, new) = (file(), file().with_extension("new"));
        let folder = file.parent().map_or(Ok(()), std::fs::create_dir_all);
        let text = self.all.borrow().saved().to_string();
        if let Err(error) = folder.and_then(|()| std::fs::write(&new, text)).and_then(|()| std::fs::rename(&new, &file)) {
            eprintln!("ashlar-tools: {}: {error}", file.display());
        }
    }

    // ---- The keys

    fn press(&self, key: &Key) {
        let second = self.second.get();
        let types = if second { key.3 } else { key.1 };
        {
            let mut all = self.all.borrow_mut();
            match key.0 {
                "rad" => all.degrees = !all.degrees,
                "AC" => all.clear(),
                "◀" => all.step(second),
                "⌫" => all.erase(),
                "±" => all.negate(),
                "=" if all.plot.is_some() => all.edit(None),
                "=" => all.equals(),
                _ if !types.is_empty() => all.insert(types),
                _ => {}
            }
        }
        // The arrows are pressed several times.
        if key.0 == "2nd" || (second && key.0 != "◀") {
            self.second.set(!second);
        }
        if key.0 == "=" {
            self.save();
        }
        self.show();
    }

    /// Returns whether the key was for the calculator.
    fn typed_key(&self, key: u32) -> bool {
        const CONTROL: u32 = 4;
        if gtk::modifiers() & CONTROL != 0 {
            let copies = key == u32::from('c') && !self.all.borrow().history.is_empty();
            if copies {
                copy(&written(self.all.borrow().answer, 15));
            }
            return copies;
        }
        {
            let mut all = self.all.borrow_mut();
            match key {
                0xff0d | 0xff8d | 0x3d if all.plot.is_some() => all.edit(None),
                0xff0d | 0xff8d | 0x3d => all.equals(),
                0xff08 => all.erase(),
                0xff1b => all.clear(),
                0xff51 | 0xff53 => all.step(key == 0xff53),
                0xffaa | 0x2a => all.insert("×"),
                0xffaf | 0x2f => all.insert("÷"),
                0xffad | 0x2d => all.insert("−"),
                0xffab => all.insert("+"),
                0xffac | 0xffae | 0x2c => all.insert("."), // also a comma, as on many keyboards
                0xffb0..=0xffb9 => all.insert(&(key - 0xffb0).to_string()),
                0x21..=0x7e => match char::from_u32(key).filter(|c| c.is_ascii_alphanumeric() || "+.^()!%".contains(*c)) {
                    Some(letter) => all.insert(&letter.to_ascii_lowercase().to_string()),
                    None => return false,
                },
                _ => return false,
            }
        }
        self.show();
        true
    }

    fn bring_back(&self, typed: Option<String>) {
        if let Some(typed) = typed {
            let mut all = self.all.borrow_mut();
            all.edit(None);
            all.clear();
            all.insert(&typed);
        }
        self.past_button.turn(false);
        self.show();
    }

    fn show(&self) {
        let all = self.all.borrow();
        let before = all.history.iter().rev().nth(usize::from(all.is_done()));
        self.before.set_button_text(&before.map_or_else(|| " ".into(), |(typed, result)| format!("{typed} = {result}")));
        let mut line: Vec<char> = all.line().chars().collect();
        if !all.is_done() {
            line.insert(all.cursor.min(line.len()), '❘');
        }
        let line: String = line.into_iter().collect();
        self.typed.set_class("long", line.chars().count() > 20);
        self.typed.set_text(&all.plot.map_or_else(|| line.clone(), |plot| format!("Y{} = {line}", plot + 1)));
        let result = match (all.error, all.is_done()) {
            (Some(error), _) => error.to_string(),
            (None, true) => format!("= {}", written(all.answer, 12)),
            (None, false) => all.preview().map_or_else(|| " ".into(), |result| format!("= {result}")),
        };
        self.result.set_text(&result);
        self.result.set_class("wrong", all.error.is_some());
        self.result.set_class("faint", !all.is_done());

        let second = self.second.get();
        for (button, key) in &self.keys {
            match key.0 {
                "2nd" => button.set_class("on", second),
                "rad" => button.set_button_text(if all.degrees { "Deg" } else { "Rad" }),
                name => button.set_button_text(if second { key.2 } else { name }),
            }
        }
        for (i, plot) in all.plots.iter().enumerate() {
            self.plot_texts[i].set_text(if plot.is_empty() { "tap to type" } else { plot });
            self.plot_texts[i].set_opacity(if plot.is_empty() { 0.5 } else { 1.0 });
            self.plots[i].set_class("on", all.plot == Some(i));
        }
        self.formulas.replace(std::array::from_fn(|i| Formula::read(&all.plots[i]).ok()));
        self.graph.redraw();
    }

    fn show_past(&self) {
        for row in self.past_rows.take() {
            self.past.remove(&row);
        }
        let all = self.all.borrow();
        if all.history.is_empty() {
            let row = app::note("What you work out is listed here.");
            let _ = self.past.clone().with(&row);
            self.past_rows.borrow_mut().push(row);
        }
        for (typed, result) in all.history.iter().rev() {
            let row = gtk::button_with(&gtk::label(&format!("{typed} = {result}")).left().cut_off()).never_focused();
            let typed = typed.clone();
            self.on_click(&row, move |window| window.bring_back(Some(typed.clone())));
            let _ = self.past.clone().with(&row);
            self.past_rows.borrow_mut().push(row);
        }
        if !all.history.is_empty() {
            let clear = gtk::button("Clear history").never_focused();
            self.on_click(&clear, |window| {
                window.all.borrow_mut().history.clear();
                window.save();
                window.past_button.turn(false);
                window.show();
            });
            let _ = self.past.clone().with(&clear);
            self.past_rows.borrow_mut().push(clear);
        }
    }

    // ---- The graph

    fn touched(&self, touch: Touch, finger: usize, at: (f64, f64)) {
        let before = self.fingers.borrow().clone();
        match touch {
            Touch::Down => {
                if before.is_empty() {
                    self.way.set(0.0);
                }
                self.fingers.borrow_mut().push((finger, at));
            }
            Touch::Move => {
                for one in self.fingers.borrow_mut().iter_mut().filter(|one| one.0 == finger) {
                    one.1 = at;
                }
                let now = self.fingers.borrow().clone();
                match (&before[..], &now[..]) {
                    ([(_, a)], [(_, b)]) => self.pull(b.0 - a.0, b.1 - a.1),
                    ([(_, a), (_, b), ..], [(_, c), (_, d), ..]) => {
                        let middle = |a: &(f64, f64), b: &(f64, f64)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                        let apart = |a: &(f64, f64), b: &(f64, f64)| (a.0 - b.0).hypot(a.1 - b.1).max(20.0);
                        let (from, to) = (middle(a, b), middle(c, d));
                        self.pull(to.0 - from.0, to.1 - from.1);
                        let (width, height) = self.size.get();
                        self.zoom_at(apart(a, b) / apart(c, d), to.0 / width, 1.0 - to.1 / height);
                        self.way.set(100.0);
                    }
                    _ => {}
                }
            }
            Touch::Up => {
                self.fingers.borrow_mut().retain(|one| one.0 != finger);
                if before.len() == 1 && self.way.get() < 10.0 {
                    self.trace(at.0);
                }
            }
        }
    }

    /// The finger moved this far, and takes the graph or the table with it.
    fn pull(&self, across: f64, down: f64) {
        self.way.set(self.way.get() + across.abs() + down.abs());
        let (width, height) = self.size.get();
        if self.table_button.is_on() {
            let (first, step) = self.table.get();
            self.table.set((first - down / ROW * STEPS[step], step));
        } else {
            let mut all = self.all.borrow_mut();
            all.view = all.view.square(width, height).moved(-across / width, down / height);
        }
        self.graph.redraw();
    }

    fn zoom(&self, times: f64) {
        self.zoom_at(times, 0.5, 0.5);
    }

    fn zoom_at(&self, times: f64, across: f64, up: f64) {
        if self.table_button.is_on() {
            let (first, step) = self.table.get();
            self.table.set((first, if times > 1.0 { (step + 1).min(STEPS.len() - 1) } else { step.saturating_sub(1) }));
        } else {
            let (width, height) = self.size.get();
            let mut all = self.all.borrow_mut();
            all.view = all.view.square(width, height).zoomed(times, across, up);
        }
        self.graph.redraw();
    }

    /// Shows the values at this place, or none any more when it is where they are shown.
    fn trace(&self, across: f64) {
        if self.table_button.is_on() {
            return;
        }
        let view = self.all.borrow().view;
        let width = self.size.get().0;
        let near = |x: f64| ((x - view.left) / view.width() * width - across).abs() < 14.0;
        let x = view.left + view.width() * across / width;
        // As round as the picture allows
        let round = 10_f64.powf((view.width() / width).log10().ceil());
        self.traced.set(if self.traced.get().is_some_and(near) { None } else { Some((x / round).round() * round) });
        self.graph.redraw();
    }

    fn draw(&self, pen: &Pen, width: f64, height: f64) {
        let night = is_night();
        let ink = |alpha: f64| if night { [0.90, 0.94, 0.98, alpha] } else { [0.08, 0.14, 0.20, alpha] };
        pen.color(if night { [0.04, 0.08, 0.12, 0.62] } else { [1.0, 1.0, 1.0, 0.72] });
        pen.rectangle(0.0, 0.0, width, height);
        pen.letters(13.0);
        if self.table_button.is_on() {
            self.draw_table(pen, width, height, &ink);
            return;
        }
        let all = self.all.borrow();
        let view = all.view.square(width, height);
        let (x_at, y_at) = (|x: f64| (x - view.left) / view.width() * width, |y: f64| (view.top - y) / view.height() * height);
        let (across, up) = (ticks(view.left, view.right, width / 70.0), ticks(view.bottom, view.top, height / 60.0));
        // Not a hair beside the line of an axis
        let is_zero = |at: f64, all: &[f64]| at == 0.0 || at.abs() < all.get(1).zip(all.first()).map_or(0.0, |(b, a)| (b - a) / 1e6);
        for x in &across {
            pen.color(ink(if is_zero(*x, &across) { 0.75 } else { 0.14 }));
            pen.line(&[(x_at(*x), 0.0), (x_at(*x), height)], 1.0);
        }
        for y in &up {
            pen.color(ink(if is_zero(*y, &up) { 0.75 } else { 0.14 }));
            pen.line(&[(0.0, y_at(*y)), (width, y_at(*y))], 1.0);
        }
        // The numbers stay in sight when the axis is not.
        let (row, column) = ((y_at(0.0) + 15.0).clamp(15.0, height - 6.0), (x_at(0.0) - 5.0).clamp(34.0, width - 5.0));
        pen.color(ink(0.72));
        for x in across.iter().filter(|x| !is_zero(**x, &across) && (14.0..width - 14.0).contains(&x_at(**x))) {
            pen.text(&written(*x, 6), x_at(*x), row, 0.5);
        }
        for y in up.iter().filter(|y| !is_zero(**y, &up) && (12.0..height - 8.0).contains(&y_at(**y))) {
            pen.text(&written(*y, 6), column, y_at(*y) + 4.0, 1.0);
        }
        let formulas = self.formulas.borrow();
        for (formula, [red, green, blue]) in formulas.iter().zip(COLORS) {
            pen.color([red, green, blue, 1.0]);
            for line in formula.iter().flat_map(|formula| curve(formula, view, (width, height), all.answer, all.degrees)) {
                pen.line(&line, 2.4);
            }
        }
        let Some(x) = self.traced.get().filter(|x| (view.left..=view.right).contains(x)) else { return };
        pen.color(ink(0.5));
        pen.line(&[(x_at(x), 0.0), (x_at(x), height)], 1.2);
        let mut texts = vec![(format!("x = {}", written(x, 6)), ink(1.0))];
        for (i, formula) in formulas.iter().enumerate() {
            let Some(y) = formula.as_ref().and_then(|formula| formula.of(x, all.answer, all.degrees).ok()) else { continue };
            let [red, green, blue] = COLORS[i];
            pen.color([red, green, blue, 1.0]);
            if (view.bottom..=view.top).contains(&y) {
                pen.dot(x_at(x), y_at(y), 5.0);
            }
            texts.push((format!("Y{} = {}", i + 1, written(y, 6)), [red, green, blue, 1.0]));
        }
        pen.letters(14.0);
        let wide = texts.iter().map(|(text, _)| pen.width_of(text)).fold(0.0, f64::max) + 20.0;
        let left = if x_at(x) + wide + 20.0 < width { x_at(x) + 10.0 } else { x_at(x) - wide - 10.0 };
        pen.color(if night { [0.05, 0.09, 0.14, 0.92] } else { [1.0, 1.0, 1.0, 0.94] });
        pen.rectangle(left, 10.0, wide, texts.len() as f64 * 21.0 + 10.0);
        for (i, (text, color)) in texts.iter().enumerate() {
            pen.color(*color);
            pen.text(text, left + 10.0, 30.0 + i as f64 * 21.0, 0.0);
        }
    }

    fn draw_table(&self, pen: &Pen, width: f64, height: f64, ink: &dyn Fn(f64) -> [f64; 4]) {
        let all = self.all.borrow();
        let formulas = self.formulas.borrow();
        let shown: Vec<_> = formulas.iter().enumerate().filter_map(|(i, formula)| Some((i, formula.as_ref()?))).collect();
        let (first, step) = self.table.get();
        let step = STEPS[step];
        let column = width / (shown.len() + 1) as f64;
        // The first line stays a round number while the finger moves the table by parts of one.
        let whole = (first / step).floor();
        let moved = (first / step - whole) * ROW;
        for i in 0..=(height / ROW) as usize + 1 {
            let (x, line) = ((whole + i as f64) * step, ROW * (i + 2) as f64 - moved);
            if line < ROW * 1.5 {
                continue;
            }
            if (whole as i64 + i as i64) % 2 == 0 {
                pen.color(ink(0.06));
                pen.rectangle(0.0, line - ROW, width, ROW);
            }
            pen.color(ink(0.95));
            pen.text(&written(x, 6), column / 2.0, line - 12.0, 0.5);
            for (place, (_, formula)) in shown.iter().enumerate() {
                let value = formula.of(x, all.answer, all.degrees).map_or_else(|_| "–".into(), |y| written(y, 6));
                pen.text(&value, column * (place as f64 + 1.5), line - 12.0, 0.5);
            }
        }
        pen.color(if is_night() { [0.10, 0.16, 0.22, 1.0] } else { [0.88, 0.92, 0.95, 1.0] });
        pen.rectangle(0.0, 0.0, width, ROW);
        pen.color(ink(1.0));
        pen.text("x", column / 2.0, ROW - 12.0, 0.5);
        for (place, (i, _)) in shown.iter().enumerate() {
            let [red, green, blue] = COLORS[*i];
            pen.color([red, green, blue, 1.0]);
            pen.text(&format!("Y{}", i + 1), column * (place as f64 + 1.5), ROW - 12.0, 0.5);
        }
    }
}

/// `graph`: with the graphs open
pub fn run(graph: bool) -> Result<(), String> {
    let asked = if graph { vec!["graph".to_string()] } else { Vec::new() };
    let Some(listener) = app::only_one(ID, &asked) else { return Ok(()) };
    crate::begin(ID)?;
    let calculator = Window::new();
    let content = calculator.build();
    let title = gtk::label("Calculator").class("title");
    let window = crate::window(&title, "Calculator", (420, 620), (&[&calculator.graph_button], &[&calculator.past_button]), &content);
    calculator.listen(&window);
    calculator.show();
    let wider = window.clone();
    calculator.graph_button.on("toggled", calculator.handler(move |calculator, _| wider.widen(if calculator.graph_button.is_on() { 940 } else { 420 }, 620)));
    app::ends_with(&window);
    calculator.graph_button.turn(graph);
    window.present();
    let button = calculator.graph_button.clone();
    app::when_asked(listener, move |asked| {
        if asked.iter().any(|word| word == "graph") {
            button.turn(true);
        }
        app::show(&window);
        app::bring_forward(ID);
    });
    gtk::run_main_loop();
    drop(calculator);
    Ok(())
}
