//! Safe calculator and unit conversion. Recursive descent over a bounded token list: no names are
//! evaluated, no I/O, no panics. Returns `None` for anything that is not clearly a calculation so
//! that normal searches (`2024-01-15`, `a-b`, `report`) are not disturbed. Owner: SF-12.
//!
//! Grammar, lowest precedence first:
//! `expr := term (('+'|'-') term)*`, `term := unary (('*'|'/'|'%') unary)*`, `unary := ('-'|'+') unary | power`,
//! `power := postfix ('^' unary)?` (right associative), `postfix := primary '%'?`,
//! `primary := number | constant | func '(' args ')' | '(' expr ')'`.
//!
//! `%` is a binary remainder when an operand follows it, otherwise a postfix percent. `a + b%` means
//! `a + a*b/100`, so `200+10%` is 220. Trigonometry uses radians; `log` is base 10.
//! Commas group thousands (`1,000,000`) except directly after `(` or `,`, where they separate
//! function arguments. Data sizes use 1024 for kb, mb, gb, tb and pb (the Explorer convention).

use std::f64::consts::{E, PI};

/// Longest accepted input in characters.
pub const MAX_INPUT_CHARS: usize = 256;
const MAX_TOKENS: usize = 128;
const MAX_DEPTH: usize = 32;
const MAX_ARGS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct CalcResult {
    pub value: f64,
    /// Thousands separated, for the result row.
    pub display: String,
    /// Plain decimal (no separators, no unit) for the clipboard.
    pub copy_text: String,
}

/// Evaluates a calculation or a unit conversion such as `10 gb in mb` or `72 f to c`.
pub fn evaluate(input: &str) -> Option<CalcResult> {
    let s = input.trim();
    if s.is_empty() || s.chars().count() > MAX_INPUT_CHARS || looks_like_date(s) {
        return None;
    }
    if let Some(result) = convert(s) {
        return Some(result);
    }
    let (value, used_op) = parse_value(s)?;
    if !used_op || !value.is_finite() {
        return None;
    }
    Some(result(value, None))
}

fn result(value: f64, unit: Option<&str>) -> CalcResult {
    let plain = plain_decimal(value);
    let display = match unit {
        Some(u) => format!("{} {u}", grouped(&plain)),
        None => grouped(&plain),
    };
    CalcResult { value, display, copy_text: plain }
}

/// `2024-01-15`, `2024/1/5`, `1.2.3`: three numeric parts joined by a date separator.
fn looks_like_date(s: &str) -> bool {
    let parts: Vec<&str> = s.split(['-', '/', '.']).collect();
    parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Parses an expression. Returns the value and whether an operator, function or percent was used.
fn parse_value(s: &str) -> Option<(f64, bool)> {
    let tokens = lex(s)?;
    let mut parser = Parser { toks: &tokens, pos: 0, depth: 0, used_op: false, pct: None };
    let value = parser.run()?;
    Some((value, parser.used_op))
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(char),
    Open,
    Close,
    Comma,
}

fn lex(s: &str) -> Option<Vec<Tok>> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if out.len() >= MAX_TOKENS {
            return None;
        }
        let next_is_digit = chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if c.is_ascii_digit() || (c == '.' && next_is_digit) {
            let allow_groups = !matches!(out.last(), Some(Tok::Open) | Some(Tok::Comma));
            let (value, next) = lex_number(&chars, i, allow_groups)?;
            out.push(Tok::Num(value));
            i = next;
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while chars.get(i).is_some_and(|ch| ch.is_ascii_alphanumeric() || *ch == '_') {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect::<String>().to_ascii_lowercase();
            out.push(Tok::Ident(name));
            continue;
        }
        out.push(match c {
            '+' | '-' | '*' | '/' | '%' | '^' => Tok::Op(c),
            '(' => Tok::Open,
            ')' => Tok::Close,
            ',' => Tok::Comma,
            _ => return None,
        });
        i += 1;
    }
    Some(out)
}

/// Reads one number starting at `start`. Returns its value and the index after it.
fn lex_number(chars: &[char], start: usize, allow_groups: bool) -> Option<(f64, usize)> {
    if chars[start] == '0' {
        let radix = match chars.get(start + 1).map(|c| c.to_ascii_lowercase()) {
            Some('x') => 16,
            Some('b') => 2,
            Some('o') => 8,
            _ => 0,
        };
        if radix != 0 {
            let mut i = start + 2;
            let mut digits = String::new();
            while let Some(d) = chars.get(i).filter(|d| d.is_digit(radix)) {
                digits.push(*d);
                i += 1;
            }
            if digits.is_empty()
                || digits.len() > 16
                || chars.get(i).is_some_and(|c| c.is_ascii_alphanumeric())
            {
                return None;
            }
            let value = u64::from_str_radix(&digits, radix).ok()?;
            return Some((value as f64, i));
        }
    }

    let mut i = start;
    let mut int = String::new();
    while let Some(d) = chars.get(i).filter(|c| c.is_ascii_digit()) {
        int.push(*d);
        i += 1;
    }
    if allow_groups && (1..=3).contains(&int.len()) {
        while chars.get(i) == Some(&',') && group_at(chars, i + 1) {
            int.extend(&chars[i + 1..i + 4]);
            i += 4;
        }
    }
    let mut text = if int.is_empty() { "0".to_string() } else { int.clone() };
    let mut frac_digits = 0;
    if chars.get(i) == Some(&'.') {
        i += 1;
        let mut frac = String::new();
        while let Some(d) = chars.get(i).filter(|c| c.is_ascii_digit()) {
            frac.push(*d);
            i += 1;
            frac_digits += 1;
        }
        if int.is_empty() && frac_digits == 0 {
            return None;
        }
        if !frac.is_empty() {
            text.push('.');
            text.push_str(&frac);
        }
    }
    if chars.get(i).is_some_and(|c| *c == 'e' || *c == 'E') {
        let mut j = i + 1;
        let mut exp = String::from("e");
        if chars.get(j).is_some_and(|c| *c == '+' || *c == '-') {
            exp.push(chars[j]);
            j += 1;
        }
        if chars.get(j).is_some_and(char::is_ascii_digit) {
            while let Some(d) = chars.get(j).filter(|c| c.is_ascii_digit()) {
                exp.push(*d);
                j += 1;
            }
            text.push_str(&exp);
            i = j;
        }
    }
    let value: f64 = text.parse().ok()?;
    Some((value, i))
}

/// Three digits at `j`, not followed by another digit: a thousands group.
fn group_at(chars: &[char], j: usize) -> bool {
    (0..3).all(|k| chars.get(j + k).is_some_and(char::is_ascii_digit))
        && !chars.get(j + 3).is_some_and(char::is_ascii_digit)
}

struct Parser<'a> {
    toks: &'a [Tok],
    pos: usize,
    depth: usize,
    used_op: bool,
    /// Span and raw value of the last postfix percent: `(first token, token after %, raw)`.
    pct: Option<(usize, usize, f64)>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Tok> {
        self.toks.get(self.pos)
    }

    fn operand_follows(&self, idx: usize) -> bool {
        matches!(self.toks.get(idx), Some(Tok::Num(_)) | Some(Tok::Ident(_)) | Some(Tok::Open))
    }

    fn enter(&mut self) -> Option<()> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        Some(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn run(&mut self) -> Option<f64> {
        let value = self.expr()?;
        (self.pos == self.toks.len()).then_some(value)
    }

    fn expr(&mut self) -> Option<f64> {
        self.enter()?;
        let r = self.expr_inner();
        self.leave();
        r
    }

    fn expr_inner(&mut self) -> Option<f64> {
        let mut acc = self.term()?;
        while let Some(Tok::Op(op)) = self.peek().filter(|t| matches!(t, Tok::Op('+' | '-'))) {
            let op = *op;
            self.pos += 1;
            let start = self.pos;
            let rhs = self.term()?;
            self.used_op = true;
            acc = match self.pct {
                Some((first, end, raw)) if first == start && end == self.pos => {
                    let delta = acc * raw / 100.0;
                    if op == '+' {
                        acc + delta
                    } else {
                        acc - delta
                    }
                }
                _ if op == '+' => acc + rhs,
                _ => acc - rhs,
            };
        }
        Some(acc)
    }

    fn term(&mut self) -> Option<f64> {
        self.enter()?;
        let r = self.term_inner();
        self.leave();
        r
    }

    fn term_inner(&mut self) -> Option<f64> {
        let mut acc = self.unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(c @ ('*' | '/'))) => *c,
                Some(Tok::Op('%')) if self.operand_follows(self.pos + 1) => '%',
                _ => break,
            };
            self.pos += 1;
            let rhs = self.unary()?;
            self.used_op = true;
            acc = match op {
                '*' => acc * rhs,
                '/' => acc / rhs,
                _ => acc % rhs,
            };
        }
        Some(acc)
    }

    fn unary(&mut self) -> Option<f64> {
        self.enter()?;
        let r = self.unary_inner();
        self.leave();
        r
    }

    fn unary_inner(&mut self) -> Option<f64> {
        match self.peek() {
            Some(Tok::Op('-')) => {
                self.pos += 1;
                Some(-self.unary()?)
            }
            Some(Tok::Op('+')) => {
                self.pos += 1;
                self.unary()
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.postfix()?;
        if let Some(Tok::Op('^')) = self.peek() {
            self.pos += 1;
            self.used_op = true;
            let exponent = self.unary()?;
            return Some(base.powf(exponent));
        }
        Some(base)
    }

    fn postfix(&mut self) -> Option<f64> {
        let first = self.pos;
        let value = self.primary()?;
        if let Some(Tok::Op('%')) = self.peek() {
            if !self.operand_follows(self.pos + 1) {
                self.pos += 1;
                self.used_op = true;
                self.pct = Some((first, self.pos, value));
                return Some(value / 100.0);
            }
        }
        Some(value)
    }

    fn primary(&mut self) -> Option<f64> {
        let tok = self.peek()?;
        self.pos += 1;
        match tok {
            Tok::Num(v) => Some(*v),
            Tok::Open => {
                let v = self.expr()?;
                self.close()?;
                Some(v)
            }
            Tok::Ident(name) => {
                if let Some(Tok::Open) = self.peek() {
                    self.pos += 1;
                    let args = self.args()?;
                    self.used_op = true;
                    call(name, &args)
                } else {
                    constant(name)
                }
            }
            _ => None,
        }
    }

    fn close(&mut self) -> Option<()> {
        match self.peek() {
            Some(Tok::Close) => {
                self.pos += 1;
                Some(())
            }
            _ => None,
        }
    }

    /// Arguments after `(`, up to and including `)`.
    fn args(&mut self) -> Option<Vec<f64>> {
        let mut out = Vec::new();
        if let Some(Tok::Close) = self.peek() {
            self.pos += 1;
            return Some(out);
        }
        loop {
            out.push(self.expr()?);
            if out.len() > MAX_ARGS {
                return None;
            }
            match self.peek()? {
                Tok::Comma => self.pos += 1,
                Tok::Close => {
                    self.pos += 1;
                    return Some(out);
                }
                _ => return None,
            }
        }
    }
}

fn constant(name: &str) -> Option<f64> {
    match name {
        "pi" => Some(PI),
        "e" => Some(E),
        _ => None,
    }
}

fn call(name: &str, args: &[f64]) -> Option<f64> {
    let one = |f: fn(f64) -> f64| match args {
        [x] => Some(f(*x)),
        _ => None,
    };
    let fold = |f: fn(f64, f64) -> f64| match args {
        [first, rest @ ..] => Some(rest.iter().fold(*first, |acc, v| f(acc, *v))),
        [] => None,
    };
    match name {
        "sqrt" => one(f64::sqrt),
        "abs" => one(f64::abs),
        "round" => one(f64::round),
        "floor" => one(f64::floor),
        "ceil" => one(f64::ceil),
        "sin" => one(f64::sin),
        "cos" => one(f64::cos),
        "tan" => one(f64::tan),
        "ln" => one(f64::ln),
        "log" => one(f64::log10),
        "min" => fold(f64::min),
        "max" => fold(f64::max),
        _ => None,
    }
}

// ---- unit conversion ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Dim {
    Data,
    Length,
    Mass,
    Temperature,
}

#[derive(Clone, Copy, Debug)]
enum Scale {
    /// Multiplier to the dimension's base unit (bytes, metres, grams).
    Factor(f64),
    Celsius,
    Fahrenheit,
    Kelvin,
}

/// Alias, dimension, scale, and the display name of the unit.
const UNITS: &[(&str, Dim, Scale, &str)] = &[
    ("b", Dim::Data, Scale::Factor(1.0), "B"),
    ("kb", Dim::Data, Scale::Factor(1024.0), "KB"),
    ("kib", Dim::Data, Scale::Factor(1024.0), "KB"),
    ("mb", Dim::Data, Scale::Factor(1024.0 * 1024.0), "MB"),
    ("mib", Dim::Data, Scale::Factor(1024.0 * 1024.0), "MB"),
    ("gb", Dim::Data, Scale::Factor(1024.0 * 1024.0 * 1024.0), "GB"),
    ("gib", Dim::Data, Scale::Factor(1024.0 * 1024.0 * 1024.0), "GB"),
    ("tb", Dim::Data, Scale::Factor(1024.0 * 1024.0 * 1024.0 * 1024.0), "TB"),
    ("tib", Dim::Data, Scale::Factor(1024.0 * 1024.0 * 1024.0 * 1024.0), "TB"),
    ("pb", Dim::Data, Scale::Factor(1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0), "PB"),
    ("pib", Dim::Data, Scale::Factor(1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0), "PB"),
    ("mm", Dim::Length, Scale::Factor(0.001), "mm"),
    ("cm", Dim::Length, Scale::Factor(0.01), "cm"),
    ("m", Dim::Length, Scale::Factor(1.0), "m"),
    ("meter", Dim::Length, Scale::Factor(1.0), "m"),
    ("meters", Dim::Length, Scale::Factor(1.0), "m"),
    ("km", Dim::Length, Scale::Factor(1000.0), "km"),
    ("inch", Dim::Length, Scale::Factor(0.0254), "inch"),
    ("inches", Dim::Length, Scale::Factor(0.0254), "inch"),
    ("ft", Dim::Length, Scale::Factor(0.3048), "ft"),
    ("feet", Dim::Length, Scale::Factor(0.3048), "ft"),
    ("foot", Dim::Length, Scale::Factor(0.3048), "ft"),
    ("yd", Dim::Length, Scale::Factor(0.9144), "yd"),
    ("yard", Dim::Length, Scale::Factor(0.9144), "yd"),
    ("yards", Dim::Length, Scale::Factor(0.9144), "yd"),
    ("mi", Dim::Length, Scale::Factor(1609.344), "mi"),
    ("mile", Dim::Length, Scale::Factor(1609.344), "mi"),
    ("miles", Dim::Length, Scale::Factor(1609.344), "mi"),
    ("mg", Dim::Mass, Scale::Factor(0.001), "mg"),
    ("g", Dim::Mass, Scale::Factor(1.0), "g"),
    ("kg", Dim::Mass, Scale::Factor(1000.0), "kg"),
    ("oz", Dim::Mass, Scale::Factor(28.349_523_125), "oz"),
    ("lb", Dim::Mass, Scale::Factor(453.592_37), "lb"),
    ("lbs", Dim::Mass, Scale::Factor(453.592_37), "lb"),
    ("t", Dim::Mass, Scale::Factor(1_000_000.0), "t"),
    ("tonne", Dim::Mass, Scale::Factor(1_000_000.0), "t"),
    ("c", Dim::Temperature, Scale::Celsius, "C"),
    ("celsius", Dim::Temperature, Scale::Celsius, "C"),
    ("f", Dim::Temperature, Scale::Fahrenheit, "F"),
    ("fahrenheit", Dim::Temperature, Scale::Fahrenheit, "F"),
    ("k", Dim::Temperature, Scale::Kelvin, "K"),
    ("kelvin", Dim::Temperature, Scale::Kelvin, "K"),
];

fn unit(name: &str) -> Option<(Dim, Scale, &'static str)> {
    UNITS.iter().find(|(alias, ..)| *alias == name).map(|(_, dim, scale, display)| (*dim, *scale, *display))
}

/// `<expression> <unit> in|to <unit>`. `None` when the input is not a conversion.
fn convert(s: &str) -> Option<CalcResult> {
    let lower = s.to_ascii_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    let at = words.iter().rposition(|w| *w == "in" || *w == "to")?;
    if words.len() - at != 2 {
        return None;
    }
    let (target_dim, target_scale, target_name) = unit(words[at + 1])?;
    let left = words[..at].join(" ");
    let split = left.rfind(|c: char| !c.is_ascii_alphabetic()).map_or(0, |i| i + 1);
    let (number, from_name) = left.split_at(split);
    let (from_dim, from_scale, _) = unit(from_name)?;
    if from_dim != target_dim {
        return None;
    }
    let (value, _) = parse_value(number)?;
    let converted = if from_dim == Dim::Temperature {
        from_celsius(to_celsius(value, from_scale), target_scale)
    } else {
        let (from_factor, to_factor) = (factor(from_scale), factor(target_scale));
        value * from_factor / to_factor
    };
    if !converted.is_finite() {
        return None;
    }
    Some(result(converted, Some(target_name)))
}

fn factor(scale: Scale) -> f64 {
    match scale {
        Scale::Factor(f) => f,
        _ => 1.0,
    }
}

fn to_celsius(value: f64, scale: Scale) -> f64 {
    match scale {
        Scale::Fahrenheit => (value - 32.0) * 5.0 / 9.0,
        Scale::Kelvin => value - 273.15,
        _ => value,
    }
}

fn from_celsius(celsius: f64, scale: Scale) -> f64 {
    match scale {
        Scale::Fahrenheit => celsius * 9.0 / 5.0 + 32.0,
        Scale::Kelvin => celsius + 273.15,
        _ => celsius,
    }
}

// ---- formatting ----

/// Up to ten decimals, trailing zeros removed, `-0` shown as `0`.
fn plain_decimal(value: f64) -> String {
    let mut s = format!("{value:.10}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".to_string();
    }
    s
}

/// Inserts thousands separators into the integer part of a plain decimal.
fn grouped(plain: &str) -> String {
    let (sign, rest) = match plain.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", plain),
    };
    let (int, frac) = match rest.find('.') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let mut out = String::with_capacity(plain.len() + int.len() / 3 + 1);
    out.push_str(sign);
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.push_str(frac);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(input: &str) -> f64 {
        evaluate(input).unwrap_or_else(|| panic!("{input:?} should evaluate")).value
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * b.abs().max(1.0)
    }

    #[test]
    fn basic_arithmetic_and_precedence() {
        assert_eq!(value("1 + 2 * 3"), 7.0);
        assert_eq!(value("(1 + 2) * 3"), 9.0);
        assert_eq!(value("10 - 4 - 3"), 3.0);
        assert_eq!(value("8 / 2 / 2"), 2.0);
        assert_eq!(value("10 % 3"), 1.0);
        assert_eq!(value("2 ^ 3 ^ 2"), 512.0);
        assert_eq!(value("-2 ^ 2"), -4.0);
        assert_eq!(value("2 ^ -1"), 0.5);
        assert_eq!(value("1.5 * 4"), 6.0);
        assert_eq!(value(".5 + 1"), 1.5);
        assert_eq!(value("5. + 1"), 6.0);
        assert_eq!(value("2e3 + 1"), 2001.0);
    }

    #[test]
    fn percent_rules() {
        assert_eq!(value("200+10%"), 220.0);
        assert_eq!(value("200-10%"), 180.0);
        assert_eq!(value("200*10%"), 20.0);
        assert_eq!(value("200 + (10)%"), 220.0);
        assert!(close(value("200 + 2*10%"), 200.2));
        assert!(close(value("200 + 10% * 2"), 200.2));
    }

    #[test]
    fn thousands_separators_and_radix_literals() {
        assert_eq!(value("1,000 + 1"), 1001.0);
        assert_eq!(value("0 + 1,234,567.5"), 1234567.5);
        assert_eq!(value("min(3,1)"), 1.0);
        assert_eq!(value("max(3, 1) + 1"), 4.0);
        assert_eq!(value("0x1F + 1"), 32.0);
        assert_eq!(value("0b101 + 0"), 5.0);
        assert_eq!(value("0o17 + 0"), 15.0);
        assert_eq!(evaluate("0 + 1,23"), None, "a comma must sit between groups of three");
    }

    #[test]
    fn functions_and_constants() {
        assert_eq!(value("sqrt(16)"), 4.0);
        assert_eq!(value("abs(-3) + 0"), 3.0);
        assert_eq!(value("round(2.5)"), 3.0);
        assert_eq!(value("floor(2.9) + ceil(0.1)"), 3.0);
        assert!(close(value("log(1000)"), 3.0));
        assert!(close(value("ln(e)"), 1.0));
        assert!(close(value("sin(pi / 2)"), 1.0));
        assert!(close(value("cos(0) + tan(0)"), 1.0));
        assert_eq!(value("min(4, 2, 8)"), 2.0);
        assert_eq!(value("max(4, 2, 8)"), 8.0);
    }

    #[test]
    fn unit_conversions() {
        let r = evaluate("10 gb in mb").unwrap();
        assert_eq!(r.value, 10240.0);
        assert_eq!(r.display, "10,240 MB");
        assert_eq!(r.copy_text, "10240");
        assert!(close(value("72 f to c"), 22.222_222_222_222_22));
        assert!(close(value("100 c in f"), 212.0));
        assert!(close(value("0 c to k"), 273.15));
        assert!(close(value("1 ft in inch"), 12.0));
        assert_eq!(value("2 kg to g"), 2000.0);
        assert_eq!(value("3gb in kb"), 3.0 * 1024.0 * 1024.0);
        assert!(value("1 mile to km") > 1.6);
        assert_eq!(evaluate("10 gb in m"), None, "data does not convert to length");
        assert_eq!(evaluate("10 gb in nope"), None);
    }

    #[test]
    fn rejects_plain_words_numbers_dates_and_file_names() {
        for input in [
            "",
            "   ",
            "42",
            "-5",
            "3.14",
            "pi",
            "e",
            "hello",
            "2024-01-15",
            "2024/1/5",
            "1.2.3",
            "a-b",
            "report-v2",
            "file.txt",
            "10:30",
            "notes to do",
            "readme in",
            "x y",
            "99999999999999999999 *",
        ] {
            assert_eq!(evaluate(input), None, "{input:?} must not be a calculation");
        }
    }

    #[test]
    fn rejects_errors_and_overflow_without_panic() {
        for input in
            ["1/0", "0/0", "10 % 0", "(1 + 2", "1 + 2)", "sqrt()", "foo(1)", "2^100000 * 2", "1e400 + 1"]
        {
            assert_eq!(evaluate(input), None, "{input:?}");
        }
        let deep = format!("{}1{} + 1", "(".repeat(40), ")".repeat(40));
        assert_eq!(evaluate(&deep), None, "nesting beyond the depth limit");
        let long = format!("1{}", " + 1".repeat(200));
        assert_eq!(evaluate(&long), None, "longer than the input limit");
    }

    #[test]
    fn display_and_copy_text() {
        assert_eq!(evaluate("0.1 + 0.2").unwrap().copy_text, "0.3");
        assert_eq!(evaluate("1 / 3").unwrap().copy_text, "0.3333333333");
        assert_eq!(plain_decimal(-0.0), "0");
        assert_eq!(plain_decimal(-2.5), "-2.5");
        assert_eq!(evaluate("1234567 + 0.5").unwrap().display, "1,234,567.5");
        assert_eq!(evaluate("-1234 - 1 + 0").unwrap().display, "-1,235");
    }

    /// Small deterministic generator so that property loops are reproducible.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    #[test]
    fn property_random_input_never_panics_and_results_are_finite() {
        const ALPHABET: &[u8] = b"0123456789+-*/%^(),. xepisqrtmin_gbmbinto\t\"'#&";
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for _ in 0..20_000 {
            let len = rng.below(40) as usize;
            let input: String =
                (0..len).map(|_| ALPHABET[rng.below(ALPHABET.len() as u64) as usize] as char).collect();
            if let Some(r) = evaluate(&input) {
                assert!(r.value.is_finite(), "{input:?}");
                let back: f64 = r.copy_text.parse().expect("copy text is a decimal");
                assert!(close(back, r.value), "{input:?}: {} vs {}", r.copy_text, r.value);
            }
        }
    }

    #[derive(Clone)]
    enum Node {
        Lit(u32),
        Neg(Box<Node>),
        Bin(char, Box<Node>, Box<Node>),
    }

    fn gen(rng: &mut Rng, depth: u32) -> Node {
        if depth == 0 || rng.below(3) == 0 {
            return Node::Lit(rng.below(999) as u32 + 1);
        }
        match rng.below(6) {
            0 => Node::Neg(Box::new(gen(rng, depth - 1))),
            k => {
                let op = ['+', '-', '*', '/'][(k as usize) % 4];
                Node::Bin(op, Box::new(gen(rng, depth - 1)), Box::new(gen(rng, depth - 1)))
            }
        }
    }

    /// Renders with full parentheses and random spacing, and evaluates the tree directly.
    fn render(rng: &mut Rng, node: &Node) -> (String, f64) {
        match node {
            Node::Lit(v) => (v.to_string(), f64::from(*v)),
            Node::Neg(inner) => {
                let (text, v) = render(rng, inner);
                (format!("(-{text})"), -v)
            }
            Node::Bin(op, l, r) => {
                let (lt, lv) = render(rng, l);
                let (rt, rv) = render(rng, r);
                let sp = if rng.below(2) == 0 { " " } else { "" };
                let v = match op {
                    '+' => lv + rv,
                    '-' => lv - rv,
                    '*' => lv * rv,
                    _ => lv / rv,
                };
                (format!("({lt}{sp}{op}{sp}{rt})"), v)
            }
        }
    }

    #[test]
    fn property_generated_expressions_match_reference() {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let mut checked = 0;
        for _ in 0..3_000 {
            let mut tree = gen(&mut rng, 4);
            if !matches!(tree, Node::Bin(..)) {
                tree = Node::Bin('+', Box::new(tree), Box::new(Node::Lit(1)));
            }
            let (text, expected) = render(&mut rng, &tree);
            if !expected.is_finite() || expected.abs() > 1e12 {
                continue;
            }
            let got = evaluate(&text).unwrap_or_else(|| panic!("{text:?} should evaluate"));
            assert!(close(got.value, expected), "{text}: {} vs {expected}", got.value);
            checked += 1;
        }
        assert!(checked > 1_000, "only {checked} cases were checked");
    }

    #[test]
    fn property_grouped_numbers_round_trip() {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        for _ in 0..5_000 {
            let n = rng.below(1_000_000_000_000);
            let digits = n.to_string();
            let mut grouped_text = String::new();
            for (i, ch) in digits.chars().enumerate() {
                if i > 0 && (digits.len() - i).is_multiple_of(3) {
                    grouped_text.push(',');
                }
                grouped_text.push(ch);
            }
            let got = evaluate(&format!("0+{grouped_text}")).expect("grouped number evaluates");
            assert_eq!(got.value, n as f64, "{grouped_text}");
        }
    }

    #[test]
    fn property_dates_never_evaluate() {
        let mut rng = Rng(0xA076_1D64_78BD_642F);
        for _ in 0..5_000 {
            let seps = ['-', '/', '.'];
            let sep = seps[rng.below(3) as usize];
            let text =
                format!("{}{sep}{}{sep}{}", rng.below(9999) + 1, rng.below(99) + 1, rng.below(9999) + 1);
            assert_eq!(evaluate(&text), None, "{text}");
        }
    }

    #[test]
    fn property_percent_identity() {
        let mut rng = Rng(0x8CB9_2BA7_2F3D_8DD7);
        for _ in 0..2_000 {
            let a = rng.below(1000) + 1;
            let b = rng.below(1000) + 1;
            let expected = a as f64 + a as f64 * b as f64 / 100.0;
            assert!(close(value(&format!("{a}+{b}%")), expected), "{a}+{b}%");
        }
    }
}
