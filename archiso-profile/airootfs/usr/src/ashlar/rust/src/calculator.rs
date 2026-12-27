//! Works out what is typed into search, like 1920/1.5 or sqrt(2)^3. Whole numbers stay exact as long as they fit.

#[derive(Clone, Copy, Debug)]
enum Number {
    Whole(i128),
    Real(f64),
}
use Number::{Real, Whole};

impl Number {
    fn real(self) -> f64 {
        match self {
            Whole(number) => number as f64,
            Real(number) => number,
        }
    }
}

const MOST_BRACKETS: u32 = 60;

struct Parser<'a> {
    rest: &'a str,
    depth: u32,
}

/// The result, or None when this is not something to calculate
pub fn calculate(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let sum = typed.strip_prefix('=').unwrap_or(typed).trim();
    let allowed = |c: char| c.is_ascii_alphanumeric() || c.is_ascii_whitespace() || "_+-*/().%^".contains(c);
    if !sum.contains(|c: char| c.is_ascii_digit()) || !sum.contains(['+', '-', '*', '/', '%', '^', '(']) || !sum.chars().all(allowed) {
        return None;
    }
    let mut parser = Parser { rest: sum, depth: 0 };
    let result = parser.sum()?;
    if !parser.rest.trim_start().is_empty() {
        return None;
    }
    match result {
        Whole(number) => Some(number.to_string()),
        Real(number) => number.is_finite().then(|| short(number)),
    }
}

/// With up to eight digits
fn short(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        return (number as i64).to_string();
    }
    let scientific = format!("{number:.7e}");
    let (digits, power) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let power: i32 = power.parse().unwrap_or(0);
    let trimmed = |digits: &str| digits.trim_end_matches('0').trim_end_matches('.').to_string();
    if (-4..8).contains(&power) {
        return trimmed(&format!("{number:.*}", (7 - power) as usize));
    }
    format!("{}e{}{:02}", trimmed(digits), if power < 0 { '-' } else { '+' }, power.abs())
}

impl Parser<'_> {
    fn take(&mut self, sign: &str) -> bool {
        let rest = self.rest.trim_start();
        let found = rest.strip_prefix(sign);
        self.rest = found.unwrap_or(rest);
        found.is_some()
    }

    fn sum(&mut self) -> Option<Number> {
        let mut left = self.product()?;
        loop {
            if self.take("+") {
                left = either(left, self.product()?, i128::checked_add, |a, b| a + b);
            } else if self.take("-") {
                left = either(left, self.product()?, i128::checked_sub, |a, b| a - b);
            } else {
                return Some(left);
            }
        }
    }

    fn product(&mut self) -> Option<Number> {
        let mut left = self.signed()?;
        loop {
            if self.take("//") {
                let right = not_zero(self.signed()?)?;
                left = either(left, right, |a, b| (b > 0).then(|| a.div_euclid(b)), |a, b| (a / b).floor());
            } else if self.take("*") {
                left = either(left, self.signed()?, i128::checked_mul, |a, b| a * b);
            } else if self.take("/") {
                left = Real(left.real() / not_zero(self.signed()?)?.real());
            } else if self.take("%") {
                // The result has the sign of the number on the right.
                let right = not_zero(self.signed()?)?;
                left = either(left, right, |a, b| a.checked_rem(b).map(|rest| if rest != 0 && (rest < 0) != (b < 0) { rest + b } else { rest }), |a, b| a - b * (a / b).floor());
            } else {
                return Some(left);
            }
        }
    }

    fn signed(&mut self) -> Option<Number> {
        self.depth += 1;
        if self.depth > MOST_BRACKETS {
            return None;
        }
        let number = if self.take("-") {
            match self.signed()? {
                Whole(number) => Whole(number.checked_neg()?),
                Real(number) => Real(-number),
            }
        } else if self.take("+") {
            self.signed()?
        } else {
            self.power()?
        };
        self.depth -= 1;
        Some(number)
    }

    /// Binds more tightly than a minus on its left: -2^2 is -4.
    fn power(&mut self) -> Option<Number> {
        let base = self.value()?;
        if !self.take("**") && !self.take("^") {
            return Some(base);
        }
        let exponent = self.signed()?;
        if exponent.real().abs() > 1000.0 {
            return None;
        }
        let whole = |a: i128, b: i128| a.checked_pow(u32::try_from(b).ok()?);
        Some(either(base, exponent, whole, f64::powf))
    }

    fn value(&mut self) -> Option<Number> {
        if self.take("(") {
            let number = self.sum()?;
            return self.take(")").then_some(number);
        }
        let name = self.rest.len() - self.rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric()).len();
        if self.rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let (name, rest) = self.rest.split_at(name);
            self.rest = rest;
            return self.named(name);
        }
        self.digits()
    }

    fn named(&mut self, name: &str) -> Option<Number> {
        match name {
            "pi" => return Some(Real(std::f64::consts::PI)),
            "e" => return Some(Real(std::f64::consts::E)),
            _ => {}
        }
        if !self.take("(") {
            return None;
        }
        let of = self.sum()?;
        if !self.take(")") {
            return None;
        }
        let function = match (name, of) {
            ("abs", Whole(number)) => return Some(Whole(number.checked_abs()?)),
            ("round", Whole(_)) => return Some(of),
            ("sqrt", _) => f64::sqrt,
            ("abs", _) => f64::abs,
            ("round", _) => f64::round_ties_even,
            ("sin", _) => f64::sin,
            ("cos", _) => f64::cos,
            ("tan", _) => f64::tan,
            ("log", _) => f64::ln,
            _ => return None,
        };
        Some(Real(function(of.real())))
    }

    fn digits(&mut self) -> Option<Number> {
        let bytes = self.rest.as_bytes();
        let run = |from: usize| from + bytes[from..].iter().take_while(|b| b.is_ascii_digit() || **b == b'_').count();
        let mut end = run(0);
        let mut whole = true;
        if bytes.get(end) == Some(&b'.') {
            whole = false;
            end = run(end + 1);
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
            let after = run(end + 1 + sign);
            if after > end + 1 + sign {
                whole = false;
                end = after;
            }
        }
        let (number, rest) = self.rest.split_at(end);
        if rest.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            return None; // like 3d
        }
        self.rest = rest;
        let number = number.replace('_', "");
        match number.parse() {
            Ok(number) if whole => Some(Whole(number)),
            _ => number.parse().ok().map(Real),
        }
    }
}

fn not_zero(number: Number) -> Option<Number> {
    (number.real() != 0.0).then_some(number)
}

/// Exact for whole numbers, unless that does not fit
fn either(a: Number, b: Number, whole: impl Fn(i128, i128) -> Option<i128>, real: impl Fn(f64, f64) -> f64) -> Number {
    if let (Whole(a), Whole(b)) = (a, b)
        && let Some(result) = whole(a, b)
    {
        return Whole(result);
    }
    Real(real(a.real(), b.real()))
}

#[cfg(test)]
mod tests {
    use super::calculate;

    #[test]
    fn calculates() {
        for (typed, result) in [
            ("1920/1.5", "1280"),
            ("=2+2", "4"),
            ("2+3*4", "14"),
            ("(2+3)*4", "20"),
            ("-2^2", "-4"),
            ("2^3^2", "512"),
            ("2**-1", "0.5"),
            ("7//2", "3"),
            ("-7//2", "-4"),
            ("7//-2", "-4"),
            ("-7%3", "2"),
            ("7%-3", "-2"),
            ("7.5%2", "1.5"),
            ("10/3", "3.3333333"),
            ("1/30000", "3.3333333e-05"),
            ("0.1+0.2", "0.3"),
            ("sqrt(2)", "1.4142136"),
            ("round(2.5)", "2"),
            ("abs(-3)*pi", "9.424778"),
            ("12345678901*98765432109", "1219326311336229232209"),
            ("1e3+.5", "1000.5"),
            ("1234567.891*10", "12345679"),
            ("2 ^ 0.5 * 2", "2.8284271"),
        ] {
            assert_eq!(calculate(typed).as_deref(), Some(result), "{typed}");
        }
    }

    #[test]
    fn leaves_other_text_alone() {
        let deep = format!("{}1", "(".repeat(5000));
        for typed in ["", "42", "hello", "3d-print", "covid-19", "1/0", "5%0", "2+", "sqrt(-1)", "wi-fi 6", "2^9999", "f(2)", "a.b(1)", "(1", &deep] {
            assert_eq!(calculate(typed), None, "{typed}");
        }
    }
}
