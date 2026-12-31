//! What Calculator works out: sums with functions, and the graphs of up to four of them. Made after Wilson's Meridian.
//! The window is in bin/ashlar-tools/calculator.rs. Search has a smaller one of its own in calculator.rs.

use crate::json::{Json, object};
use std::f64::consts::{E, PI};

const FUNCTIONS: [&str; 20] = [
    "asin", "acos", "atan", "sinh", "cosh", "tanh", "sqrt", "cbrt", "abs", "floor", "ceil", "round", "exp", "sign", "log2", "sin", "cos", "tan",
    "ln", "log",
];
const MOST_DEEP: u32 = 80;
const MOST_HISTORY: usize = 50;
pub const PLOTS: usize = 4;

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Number(f64),
    X,
    Answer,
    Minus(Box<Node>),
    Factorial(Box<Node>),
    Percent(Box<Node>),
    Two(char, Box<Node>, Box<Node>),
    Call(&'static str, Box<Node>),
}

/// Something typed that has been understood, to be worked out for many x
#[derive(Clone, Debug, PartialEq)]
pub struct Formula(Node);

struct Parser {
    rest: Vec<char>,
    at: usize,
    deep: u32,
}

type Told<T> = Result<T, &'static str>;
const UNFINISHED: &str = "Something is missing at the end";

impl Formula {
    pub fn read(typed: &str) -> Told<Formula> {
        let rest = typed.chars().flat_map(|c| match c {
            '×' | '·' => vec!['*'],
            '÷' => vec!['/'],
            '−' | '–' => vec!['-'],
            'π' => " pi ".chars().collect(),
            '√' => "sqrt".chars().collect(),
            '²' => vec!['^', '2'],
            '³' => vec!['^', '3'],
            c => vec![c.to_ascii_lowercase()],
        });
        let mut parser = Parser { rest: rest.collect(), at: 0, deep: 0 };
        let node = parser.sum()?;
        match parser.next() {
            None => Ok(Formula(node)),
            Some(')') => Err("There is a ) too many"),
            Some(_) => Err("This cannot be read"),
        }
    }

    pub fn of(&self, x: f64, answer: f64, degrees: bool) -> Told<f64> {
        let result = self.0.value(&Known { x, answer, degrees })?;
        if result.is_finite() { Ok(result) } else { Err("The result is too large") }
    }
}

impl Parser {
    fn next(&mut self) -> Option<char> {
        while self.rest.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
        self.rest.get(self.at).copied()
    }

    fn take(&mut self, wanted: char) -> bool {
        let found = self.next() == Some(wanted);
        self.at += usize::from(found);
        found
    }

    fn sum(&mut self) -> Told<Node> {
        let mut left = self.product()?;
        loop {
            let sign = if self.take('+') { '+' } else if self.take('-') { '-' } else { return Ok(left) };
            let right = match self.product()? {
                // 200 + 10% is 220, as on every small calculator.
                Node::Percent(part) => Node::Two('*', left.clone().into(), Node::Percent(part).into()),
                right => right,
            };
            left = Node::Two(sign, left.into(), right.into());
        }
    }

    fn product(&mut self) -> Told<Node> {
        let mut left = self.signed()?;
        loop {
            let sign = if self.take('*') {
                '*'
            } else if self.take('/') {
                '/'
            } else if self.next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '(' || c == '.') {
                '*' // 2x, 3(4+5)
            } else {
                return Ok(left);
            };
            left = Node::Two(sign, left.into(), self.signed()?.into());
        }
    }

    fn signed(&mut self) -> Told<Node> {
        self.deep += 1;
        if self.deep > MOST_DEEP {
            return Err("This is too long");
        }
        let node = if self.take('-') {
            Node::Minus(self.signed()?.into())
        } else if self.take('+') {
            self.signed()?
        } else {
            self.power()?
        };
        self.deep -= 1;
        Ok(node)
    }

    /// Binds more tightly than a minus on its left: -2^2 is -4.
    fn power(&mut self) -> Told<Node> {
        let mut base = self.value()?;
        loop {
            if self.take('!') {
                base = Node::Factorial(base.into());
            } else if self.take('%') {
                base = Node::Percent(base.into());
            } else {
                break;
            }
        }
        if self.take('^') { Ok(Node::Two('^', base.into(), self.signed()?.into())) } else { Ok(base) }
    }

    /// Brackets that are still open at the end are closed there.
    fn inside(&mut self) -> Told<Node> {
        let node = self.sum()?;
        if self.take(')') || self.next().is_none() { Ok(node) } else { Err("A ) is missing") }
    }

    fn value(&mut self) -> Told<Node> {
        let Some(first) = self.next() else { return Err(UNFINISHED) };
        if self.take('(') {
            return self.inside();
        }
        if first.is_ascii_digit() || first == '.' {
            return self.number();
        }
        if !first.is_ascii_alphabetic() {
            return Err("A number is missing");
        }
        let starts = |word: &str| word.chars().enumerate().all(|(i, c)| self.rest.get(self.at + i) == Some(&c));
        if let Some(name) = FUNCTIONS.into_iter().find(|name| starts(name)) {
            self.at += name.len();
            // Without brackets it is of what stands next to it: sin x
            let of = if self.take('(') { self.inside()? } else { self.power()? };
            return Ok(Node::Call(name, of.into()));
        }
        for (name, node) in [("ans", Node::Answer), ("pi", Node::Number(PI)), ("e", Node::Number(E)), ("x", Node::X)] {
            if starts(name) {
                self.at += name.len();
                return Ok(node);
            }
        }
        Err("This name is not known")
    }

    fn number(&mut self) -> Told<Node> {
        let digits = |from: usize| from + self.rest[from..].iter().take_while(|c| c.is_ascii_digit()).count();
        let mut end = digits(self.at);
        if self.rest.get(end) == Some(&'.') {
            end = digits(end + 1);
        }
        // 1.5e9, but 2e is twice e
        if self.rest.get(end) == Some(&'e') {
            let from = end + 1 + usize::from(matches!(self.rest.get(end + 1), Some('+' | '-')));
            // A sign alone does not make it one: 2e+3 is typed for 2·e + 3 as often, but every calculator reads 2000.
            if self.rest.get(from).is_some_and(char::is_ascii_digit) {
                end = digits(from);
            }
        }
        if self.rest.get(end) == Some(&'.') {
            return Err("This is not a number");
        }
        let text: String = self.rest[self.at..end].iter().collect();
        self.at = end;
        text.parse().map(Node::Number).map_err(|_| "This is not a number")
    }
}

struct Known {
    x: f64,
    answer: f64,
    degrees: bool,
}

impl Node {
    fn value(&self, known: &Known) -> Told<f64> {
        Ok(match self {
            Node::Number(number) => *number,
            Node::X => known.x,
            Node::Answer => known.answer,
            Node::Minus(of) => -of.value(known)?,
            Node::Percent(of) => of.value(known)? / 100.0,
            Node::Factorial(of) => {
                let number = of.value(known)?;
                if number < 0.0 || number.fract() != 0.0 {
                    return Err("! is only for whole numbers");
                }
                if number > 170.0 {
                    return Err("The result is too large");
                }
                (2..=number as u32).map(f64::from).product()
            }
            Node::Two(sign, left, right) => {
                let (left, right) = (left.value(known)?, right.value(known)?);
                match sign {
                    '+' => left + right,
                    '-' => left - right,
                    '*' => left * right,
                    '/' if right == 0.0 => return Err("Nothing can be divided by 0"),
                    '/' => left / right,
                    _ => {
                        let power = left.powf(right);
                        if power.is_nan() {
                            return Err("There is no such power");
                        }
                        power
                    }
                }
            }
            Node::Call(name, of) => call(name, of.value(known)?, known.degrees)?,
        })
    }
}

fn call(name: &str, of: f64, degrees: bool) -> Told<f64> {
    let angle = if degrees { of.to_radians() } else { of };
    let back = |angle: f64| if degrees { angle.to_degrees() } else { angle };
    // The sine of 180 degrees is 0, and not 0.0000000000000001.
    let clean = |value: f64| if value.abs() < 1e-15 { 0.0 } else { value };
    let known = |fine: bool, result: f64| if fine { Ok(result) } else { Err("There is no result for this number") };
    match name {
        "sin" => Ok(clean(angle.sin())),
        "cos" => Ok(clean(angle.cos())),
        "tan" => known(angle.cos().abs() > 1e-15, clean(angle.tan())),
        "asin" => known(of.abs() <= 1.0, back(of.asin())),
        "acos" => known(of.abs() <= 1.0, back(of.acos())),
        "atan" => Ok(back(of.atan())),
        "sinh" => Ok(of.sinh()),
        "cosh" => Ok(of.cosh()),
        "tanh" => Ok(of.tanh()),
        "sqrt" => known(of >= 0.0, of.sqrt()),
        "cbrt" => Ok(of.cbrt()),
        "abs" => Ok(of.abs()),
        "floor" => Ok(of.floor()),
        "ceil" => Ok(of.ceil()),
        "round" => Ok(of.round()),
        "exp" => Ok(of.exp()),
        "sign" => Ok(if of == 0.0 { 0.0 } else { of.signum() }),
        "log2" => known(of > 0.0, of.log2()),
        "ln" => known(of > 0.0, of.ln()),
        "log" => known(of > 0.0, of.log10()),
        _ => Err("This name is not known"),
    }
}

/// With up to this many digits, without zeros at the end
pub fn written(number: f64, digits: usize) -> String {
    if number == 0.0 {
        return "0".into();
    }
    let scientific = format!("{number:.*e}", digits - 1);
    let (part, power) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let power: i32 = power.parse().unwrap_or(0);
    let trimmed = |text: &str| if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_string() } else { text.to_string() };
    if (-6..digits as i32).contains(&power) {
        return trimmed(&format!("{number:.*}", (digits as i32 - 1 - power) as usize));
    }
    format!("{}e{power}", trimmed(part))
}

/// The part of the plane that the graph shows
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub left: f64,
    pub right: f64,
    pub bottom: f64,
    pub top: f64,
}

pub const USUAL: View = View { left: -10.0, right: 10.0, bottom: -10.0, top: 10.0 };

impl View {
    pub fn width(&self) -> f64 {
        self.right - self.left
    }
    pub fn height(&self) -> f64 {
        self.top - self.bottom
    }
    /// The same middle and width, and as high as one step up is as long as one to the side
    pub fn square(self, width: f64, height: f64) -> View {
        let (middle, half) = ((self.top + self.bottom) / 2.0, self.width() * height / width.max(1.0) / 2.0);
        View { bottom: middle - half, top: middle + half, ..self }
    }
    /// Moved by parts of its size
    pub fn moved(self, across: f64, up: f64) -> View {
        let (across, up) = (self.width() * across, self.height() * up);
        let moved = View { left: self.left + across, right: self.right + across, bottom: self.bottom + up, top: self.top + up };
        if moved.is_fine() { moved } else { self }
    }
    /// More of the plane when `times` is above 1. The place at these parts of the picture stays where it is.
    pub fn zoomed(self, times: f64, across: f64, up: f64) -> View {
        let (x, y) = (self.left + self.width() * across, self.bottom + self.height() * up);
        let zoomed = View {
            left: x - (x - self.left) * times,
            right: x + (self.right - x) * times,
            bottom: y - (y - self.bottom) * times,
            top: y + (self.top - y) * times,
        };
        if zoomed.is_fine() { zoomed } else { self }
    }
    /// Not so small or so far away that numbers have no digits left for it
    fn is_fine(&self) -> bool {
        let far = [self.left, self.right, self.bottom, self.top].into_iter().fold(1.0, |far: f64, at| far.max(at.abs()));
        self.width() > far * 1e-9 && self.height() > far * 1e-9 && far < 1e12
    }
}

/// Round numbers between these two, about this many
pub fn ticks(least: f64, most: f64, about: f64) -> Vec<f64> {
    let rough = (most - least) / about.max(1.0);
    if !rough.is_finite() || rough <= 0.0 {
        return Vec::new();
    }
    let power = 10_f64.powf(rough.log10().floor());
    let step = power * match rough / power { part if part < 1.5 => 1.0, part if part < 3.5 => 2.0, part if part < 7.5 => 5.0, _ => 10.0 };
    let (first, last) = ((least / step).ceil() as i64, (most / step).floor() as i64);
    (first..=last).take(60).map(|i| i as f64 * step).collect()
}

/// The lines of a graph, in points from the top left corner. Where there is no result, or it jumps, a new line begins.
pub fn curve(formula: &Formula, view: View, (width, height): (f64, f64), answer: f64, degrees: bool) -> Vec<Vec<(f64, f64)>> {
    let mut lines: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut before: Option<f64> = None;
    let steps = (width / 1.5).ceil().max(2.0) as usize;
    for step in 0..=steps {
        let part = step as f64 / steps as f64;
        let y = formula.of(view.left + view.width() * part, answer, degrees).ok();
        if let Some(y) = y {
            // From far above to far below, like the tangent
            let jumps = before.is_some_and(|before| (y - before).abs() > view.height() * 2.0 && (y > view.top) != (before > view.top) && (y < view.bottom) != (before < view.bottom));
            let down = ((view.top - y) / view.height() * height).clamp(-height * 4.0, height * 5.0);
            match lines.last_mut() {
                Some(line) if before.is_some() && !jumps => line.push((width * part, down)),
                _ => lines.push(vec![(width * part, down)]),
            }
        }
        before = y;
    }
    lines
}

/// Everything about the calculator that is kept until the next time
pub struct Calculator {
    pub typed: String,
    /// Where the next key goes, in letters
    pub cursor: usize,
    pub error: Option<&'static str>,
    /// = was the last key, so the next one begins something new
    done: bool,
    pub degrees: bool,
    pub answer: f64,
    /// What was typed, and its result
    pub history: Vec<(String, String)>,
    pub plots: [String; PLOTS],
    /// The function that the keys go to, instead of the sum
    pub plot: Option<usize>,
    pub view: View,
}

impl Default for Calculator {
    fn default() -> Self {
        let plots = ["sin(x)", "", "", ""].map(String::from);
        Self { typed: String::new(), cursor: 0, error: None, done: false, degrees: false, answer: 0.0, history: Vec::new(), plots, plot: None, view: USUAL }
    }
}

impl Calculator {
    pub fn load(saved: &Json) -> Self {
        let mut all = Self { degrees: saved.flag("degrees", false), answer: saved.number("answer").unwrap_or(0.0), ..Self::default() };
        for (plot, saved) in all.plots.iter_mut().zip(saved.get("plots").map(Json::list).unwrap_or_default()) {
            if let Json::Text(saved) = saved {
                plot.clone_from(saved);
            }
        }
        let entry = |entry: &Json| (entry.text("typed").to_string(), entry.text("result").to_string());
        all.history = saved.get("history").map(Json::list).unwrap_or_default().iter().map(entry).collect();
        let edge = |name| saved.number(name);
        if let (Some(left), Some(right), Some(bottom), Some(top)) = (edge("left"), edge("right"), edge("bottom"), edge("top")) {
            all.view = Some(View { left, right, bottom, top }).filter(View::is_fine).unwrap_or(USUAL);
        }
        all
    }

    pub fn saved(&self) -> Json {
        let history = self.history.iter().map(|(typed, result)| object([("typed", typed.as_str().into()), ("result", result.as_str().into())]));
        object([
            ("degrees", self.degrees.into()),
            ("answer", self.answer.into()),
            ("history", Json::List(history.collect())),
            ("plots", Json::List(self.plots.iter().map(|plot| plot.as_str().into()).collect())),
            ("left", self.view.left.into()),
            ("right", self.view.right.into()),
            ("bottom", self.view.bottom.into()),
            ("top", self.view.top.into()),
        ])
    }

    /// What the keys change
    pub fn line(&self) -> &str {
        self.plot.map_or(&self.typed, |plot| &self.plots[plot])
    }

    fn change(&mut self, change: impl FnOnce(&mut Vec<char>, &mut usize)) {
        let line = self.plot.map_or(&mut self.typed, |plot| &mut self.plots[plot]);
        let mut letters: Vec<char> = line.chars().collect();
        self.cursor = self.cursor.min(letters.len());
        change(&mut letters, &mut self.cursor);
        *line = letters.into_iter().collect();
        self.error = None;
        self.done = false;
    }

    /// The keys go to this function from now on, or to the sum.
    pub fn edit(&mut self, plot: Option<usize>) {
        self.plot = plot;
        self.cursor = self.line().chars().count();
        self.error = None;
        self.done = false;
    }

    pub fn insert(&mut self, text: &str) {
        if self.done && self.plot.is_none() {
            // What goes on with the result, and what begins something new
            let goes_on = text.starts_with(['+', '-', '−', '×', '÷', '*', '/', '^', '!', '%']);
            self.typed = if goes_on { "ans".into() } else { String::new() };
            self.cursor = self.typed.len();
        }
        self.change(|letters, cursor| {
            letters.splice(*cursor..*cursor, text.chars());
            *cursor += text.chars().count();
        });
    }

    /// Takes away the last letter, or the whole name of a function with its bracket.
    pub fn erase(&mut self) {
        self.change(|letters, cursor| {
            let before: String = letters[..*cursor].iter().collect();
            let names = FUNCTIONS.iter().map(|name| format!("{name}(")).chain(["ans".into()]);
            let count = names.filter(|name| before.ends_with(name.as_str())).map(|name| name.len()).max().unwrap_or(1).min(*cursor);
            letters.drain(*cursor - count..*cursor);
            *cursor -= count;
        });
    }

    pub fn clear(&mut self) {
        self.change(|letters, cursor| {
            letters.clear();
            *cursor = 0;
        });
    }

    pub fn step(&mut self, right: bool) {
        let end = self.line().chars().count();
        self.done = false;
        self.cursor = if right { (self.cursor + 1).min(end) } else { self.cursor.min(end).saturating_sub(1) };
    }

    /// The other sign for everything
    pub fn negate(&mut self) {
        if self.done && self.plot.is_none() {
            return self.insert("×(−1)");
        }
        self.change(|letters, cursor| {
            if letters.starts_with(&['−', '(']) && letters.ends_with(&[')']) {
                letters.pop();
                letters.drain(..2);
            } else if letters.is_empty() {
                letters.push('−');
            } else {
                letters.splice(0..0, ['−', '(']);
                letters.push(')');
            }
            *cursor = letters.len();
        });
    }

    /// The result so far, when there is more than a number
    pub fn preview(&self) -> Option<String> {
        if self.plot.is_some() || self.done || self.typed.trim().parse::<f64>().is_ok() {
            return None;
        }
        Some(written(Formula::read(&self.typed).ok()?.of(0.0, self.answer, self.degrees).ok()?, 12))
    }

    pub fn equals(&mut self) {
        if self.plot.is_some() || self.typed.trim().is_empty() {
            return;
        }
        match Formula::read(&self.typed).and_then(|formula| formula.of(0.0, self.answer, self.degrees)) {
            Ok(result) => {
                self.answer = result;
                let entry = (self.typed.clone(), written(result, 12));
                if self.history.last() != Some(&entry) {
                    self.history.push(entry);
                }
                let old = self.history.len().saturating_sub(MOST_HISTORY);
                self.history.drain(..old);
                self.done = true;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// The result is what is to be seen, and not what is typed
    pub fn is_done(&self) -> bool {
        self.done && self.plot.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(typed: &str) -> String {
        Formula::read(typed).and_then(|formula| formula.of(3.0, 7.0, false)).map_or_else(String::from, |result| written(result, 12))
    }

    #[test]
    fn works_out_sums() {
        for (typed, wanted) in [
            ("2+3×4", "14"), ("(2+3)×4", "20"), ("-2^2", "-4"), ("2^3^2", "512"), ("2^-1", "0.5"), ("10÷4", "2.5"), ("0.1+0.2", "0.3"),
            ("1÷3", "0.333333333333"), ("2x", "6"), ("2x^2", "18"), ("3(4+5)", "27"), ("(1+1)(2+2)", "8"), ("2π", "6.28318530718"),
            ("√(16)", "4"), ("√16+9", "13"), ("sqrt 2", "1.41421356237"), ("sin(0)", "0"), ("sin(π)", "0"), ("cos(π)", "-1"), ("ln(e)", "1"),
            ("log(1000)", "3"), ("log2(8)", "3"), ("5!", "120"), ("3!!", "720"), ("170!", "7.25741561531e306"), ("ans+1", "8"), ("2ans", "14"),
            ("50%", "0.5"), ("200+10%", "220"), ("200-10%", "180"), ("200×10%", "20"), ("1.5e9", "1500000000"), ("2e", "5.43656365692"),
            ("x²", "9"), ("x³", "27"), ("xsin(0)", "0"), ("max", "This name is not known"), ("(1+2", "3"), ("sin(cos(0", "0.841470984808"),
            ("10^20", "1e20"), ("1÷8000000", "1.25e-7"), ("abs(-3)", "3"), ("123456789×1000", "123456789000"), ("exp(1)", "2.71828182846"),
            ("1÷0", "Nothing can be divided by 0"), ("√(-1)", "There is no result for this number"), ("(-8)^0.5", "There is no such power"),
            ("171!", "The result is too large"), ("1.5!", "! is only for whole numbers"), ("2+", "Something is missing at the end"),
            ("2)", "There is a ) too many"), ("2+×3", "A number is missing"), ("", "Something is missing at the end"), ("2$", "This cannot be read"),
            ("1.2.3", "This is not a number"), (".", "This is not a number"),
        ] {
            assert_eq!(result(typed), wanted, "{typed}");
        }
        assert_eq!(result(&"(".repeat(5000)), "This is too long");
    }

    #[test]
    fn degrees() {
        let of = |typed: &str| written(Formula::read(typed).unwrap().of(0.0, 0.0, true).unwrap_or(f64::MAX), 12);
        assert_eq!([of("sin(30)"), of("sin(180)"), of("cos(90)"), of("tan(45)"), of("asin(1)")], ["0.5", "0", "0", "1", "90"]);
        assert!(Formula::read("tan(90)").unwrap().of(0.0, 0.0, true).is_err());
    }

    fn press(all: &mut Calculator, keys: &[&str]) {
        for key in keys {
            match *key {
                "=" => all.equals(),
                "⌫" => all.erase(),
                "(−)" => all.negate(),
                key => all.insert(key),
            }
        }
    }

    #[test]
    fn the_keys() {
        let mut all = Calculator::default();
        press(&mut all, &["1", "2", "×", "3"]);
        assert_eq!((all.preview().as_deref(), all.is_done()), (Some("36"), false));
        press(&mut all, &["="]);
        assert_eq!((all.answer, all.history.last().unwrap().1.as_str(), all.is_done()), (36.0, "36", true));
        // Goes on with the result, and then begins anew
        press(&mut all, &["+", "4", "="]);
        assert_eq!((all.typed.as_str(), all.answer), ("ans+4", 40.0));
        press(&mut all, &["5"]);
        assert_eq!((all.typed.as_str(), all.cursor, all.preview()), ("5", 1, None));
        press(&mut all, &["×", "sin(", "⌫"]);
        assert_eq!(all.typed, "5×");
        press(&mut all, &["="]);
        assert_eq!((all.error, all.typed.as_str()), (Some(UNFINISHED), "5×"));
        press(&mut all, &["2", "(−)"]);
        assert_eq!((all.typed.as_str(), all.error), ("−(5×2)", None));
        press(&mut all, &["(−)"]);
        assert_eq!(all.typed, "5×2");
        all.step(false);
        press(&mut all, &["1"]);
        assert_eq!(all.typed, "5×12");
        all.clear();
        press(&mut all, &["⌫"]);
        assert_eq!((all.typed.as_str(), all.cursor), ("", 0));
        // The keys go to a function instead.
        all.edit(Some(0));
        press(&mut all, &["⌫", "⌫", "⌫", "x", "²"]);
        assert_eq!((all.plots[0].as_str(), all.typed.as_str()), ("x²", ""));
    }

    #[test]
    fn everything_is_there_the_next_time() {
        let mut all = Calculator { degrees: true, ..Calculator::default() };
        press(&mut all, &["6", "×", "7", "="]);
        all.plots[2] = "x²".into();
        all.view = USUAL.zoomed(0.5, 0.5, 0.5);
        let again = Calculator::load(&Json::parse(&all.saved().to_string()).unwrap());
        assert_eq!((again.degrees, again.answer, &again.history, &again.plots, again.view), (true, 42.0, &all.history, &all.plots, all.view));
        assert_eq!(Calculator::load(&Json::Null).plots[0], "sin(x)");
    }

    #[test]
    fn the_view_moves_and_zooms() {
        let near = USUAL.zoomed(0.5, 0.0, 1.0);
        assert_eq!(near, View { left: -10.0, right: 0.0, bottom: 0.0, top: 10.0 });
        assert_eq!(near.moved(1.0, -0.5), View { left: 0.0, right: 10.0, bottom: -5.0, top: 5.0 });
        assert_eq!(USUAL.square(200.0, 100.0), View { bottom: -5.0, top: 5.0, ..USUAL });
        let mut view = USUAL;
        for _ in 0..500 {
            view = view.zoomed(0.5, 0.3, 0.3);
        }
        assert!(view.width() > 1e-9);
        assert_eq!(ticks(-10.0, 10.0, 8.0), [-10.0, -8.0, -6.0, -4.0, -2.0, 0.0, 2.0, 4.0, 6.0, 8.0, 10.0]);
        assert!(ticks(0.0, 0.0, 8.0).is_empty() && ticks(1e11, 1e11 + 5.0, 5.0).len() == 6);
    }

    #[test]
    fn a_curve_has_gaps() {
        let lines = |typed: &str| curve(&Formula::read(typed).unwrap(), USUAL, (300.0, 300.0), 0.0, false);
        assert_eq!(lines("x").len(), 1);
        assert_eq!((lines("x")[0][0], lines("x")[0].last().copied()), ((0.0, 300.0), Some((300.0, 0.0))));
        let root = lines("√(x)");
        assert!(root.len() == 1 && root[0][0].0 >= 150.0);
        assert!((6..=8).contains(&lines("tan(x)").len()), "{}", lines("tan(x)").len());
        assert_eq!(lines("1÷x").len(), 2);
        assert!(lines("x^9").iter().flatten().all(|(_, y)| y.abs() <= 1500.0));
    }
}
