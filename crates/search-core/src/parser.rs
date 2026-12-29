//! Query grammar (docs/SEARCH.md). Owner: SF-02.
use crate::kinds;
use crate::query::{Query, Scope, Term, TermKind};
use crate::text::fold;

/// Longer input is cut here (in characters).
const MAX_CHARS: usize = 1024;
const DAY: i64 = 86_400;

/// A user defined filter keyword, e.g. `src:` -> `rs;toml;c`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomFilter {
    /// Without the colon, folded.
    pub keyword: String,
    pub exts: Vec<String>,
    /// `Some(true)`: folders only, `Some(false)`: files only.
    pub dirs: Option<bool>,
    /// Restrict to these folders (absolute paths); empty means anywhere.
    pub folders: Vec<String>,
}

/// Everything the parser needs from outside, so that it stays pure and testable.
#[derive(Clone, Debug, Default)]
pub struct ParseContext {
    pub custom_filters: Vec<CustomFilter>,
    /// Current time in Unix seconds and the local offset from UTC in seconds, for `date:today`.
    pub now: i64,
    pub utc_offset: i32,
}

/// Input that must not run because running it would search somewhere else than the user asked.
#[derive(Clone, Debug, PartialEq)]
pub struct ParseError(pub String);

struct Token<'a> {
    neg: bool,
    text: &'a str,
    quoted: bool,
    /// A quoted token whose closing quote has been typed.
    closed: bool,
    /// A quote follows without white space (`ext:"rs"`).
    glued: bool,
}

fn lex(mut rest: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return out;
        }
        let mut neg = false;
        if let Some(r) = rest.strip_prefix('-') {
            if r.starts_with(|c: char| !c.is_whitespace()) {
                (neg, rest) = (true, r);
            }
        }
        let (text, quoted, closed, glued);
        if let Some(r) = rest.strip_prefix('"') {
            (quoted, glued) = (true, false);
            (text, closed, rest) = match r.find('"') {
                Some(i) => (&r[..i], true, &r[i + 1..]),
                None => (r, false, ""),
            };
        } else {
            let end = rest.find(|c: char| c.is_whitespace() || c == '"').unwrap_or(rest.len());
            (text, rest) = rest.split_at(end);
            (quoted, closed, glued) = (false, false, rest.starts_with('"'));
        }
        out.push(Token { neg, text, quoted, closed, glued });
    }
}

pub fn parse(input: &str, ctx: &ParseContext) -> Result<Query, ParseError> {
    let input = input.char_indices().nth(MAX_CHARS).map_or(input, |(i, _)| &input[..i]);
    let mut tokens = lex(input);
    let mut q = Query::default();
    let following = tokens.len() > 1;
    let mut i = 0;
    if let Some(t) = tokens.first_mut().filter(|t| !t.neg) {
        if scope_token(&mut q, t, following)? {
            i = 1;
        }
    }
    while let Some(t) = tokens.get(i) {
        i += 1;
        if t.quoted {
            push(&mut q, t.neg, t.text, TermKind::Phrase);
        } else if word(&mut q, t.neg, t.text, value_after(t, tokens.get(i)), ctx)? {
            i += 1;
        }
    }
    Ok(q)
}

/// The quoted text glued to `t`, usable as a filter value.
fn value_after<'a>(t: &Token, next: Option<&Token<'a>>) -> Option<&'a str> {
    next.filter(|n| t.glued && !n.neg).map(|n| n.text)
}

fn push(q: &mut Query, neg: bool, text: &str, kind: TermKind) {
    if !text.is_empty() {
        let list = if neg { &mut q.negatives } else { &mut q.terms };
        list.push(Term { text: fold(text), kind });
    }
}

enum Root {
    Drive(char),
    /// `\\server\share`
    Unc(String),
}

fn is_drive(s: &str) -> bool {
    matches!(s.as_bytes(), [l, b':', ..] if l.is_ascii_alphabetic())
}

/// Splits an absolute path (backslashes only) into its root and the components below it.
/// `None` for anything that is not absolute, including a UNC path without a share.
fn split_abs(path: &str) -> Option<(Root, Vec<&str>)> {
    let mut p = path;
    let mut unc = None;
    if let Some(v) = p.strip_prefix(r"\\?\") {
        match v.get(..4) {
            Some(u) if u.eq_ignore_ascii_case("UNC\\") => unc = Some(&v[4..]),
            _ if is_drive(v) => p = v,
            _ => return None,
        }
    }
    if let Some(u) = unc.or_else(|| p.strip_prefix(r"\\")) {
        let mut parts = u.split('\\').filter(|c| !c.is_empty());
        let (server, share) = (parts.next()?, parts.next()?);
        if [server, share].iter().any(|c| matches!(*c, "." | ".." | "?")) {
            return None;
        }
        return Some((Root::Unc(format!(r"\\{server}\{share}")), parts.collect()));
    }
    if !is_drive(p) || !(p.len() == 2 || p.as_bytes()[2] == b'\\') {
        return None;
    }
    let letter = p.as_bytes()[0].to_ascii_uppercase() as char;
    Some((Root::Drive(letter), p[2..].split('\\').filter(|c| !c.is_empty()).collect()))
}

/// Resolves `.` and `..` (never above the root) and joins.
fn make_scope(root: Root, comps: &[&str]) -> Scope {
    let mut kept: Vec<&str> = Vec::new();
    for &c in comps {
        match c {
            "." => {}
            ".." => {
                kept.pop();
            }
            _ => kept.push(c),
        }
    }
    let mut path = match root {
        Root::Drive(d) if kept.is_empty() => return Scope::Drive(d),
        Root::Drive(d) => format!("{d}:"),
        Root::Unc(u) => u,
    };
    for c in kept {
        path.push('\\');
        path.push_str(c);
    }
    Scope::Dir(path)
}

/// Handles a scope in the first token. Returns whether the token was consumed.
///
/// Completion rule: while the user types `E:\Proj` the last component may be unfinished. When the
/// path is the only token, has no trailing separator and is not a closed quote, the scope is its
/// parent and the last component is an ordinary `Plain` term. Otherwise the whole path is the scope.
/// A drive root or `\\server\share` is never split. A wildcard last component is always a pattern.
fn scope_token(q: &mut Query, t: &mut Token, following: bool) -> Result<bool, ParseError> {
    let path = t.text.replace('/', r"\");
    let drive = is_drive(&path);
    let absolute = drive && (path.len() == 2 || path.as_bytes()[2] == b'\\');
    if !absolute && !path.starts_with(r"\\") {
        // `E:repo` is drive E plus the term, not a drive relative path. The rest of the token is
        // left for the caller to read as an ordinary word.
        if drive && !t.quoted {
            q.scope = Scope::Drive(path.as_bytes()[0].to_ascii_uppercase() as char);
            t.text = &t.text[2..];
        }
        return Ok(false);
    }
    let Some((root, mut comps)) = split_abs(&path) else {
        return if following {
            Err(ParseError(format!("incomplete network path: {}", t.text)))
        } else {
            Ok(true)
        };
    };
    let complete = t.closed || following || path.ends_with('\\');
    let mut last = None;
    if let Some(&c) = comps.last() {
        if c.contains(['*', '?']) || (!complete && c != "." && c != "..") {
            last = comps.pop();
        }
    }
    q.scope = make_scope(root, &comps);
    if let Some(name) = last {
        if name.contains(['*', '?']) {
            name_term(q, false, name);
        } else {
            push(q, false, name, TermKind::Plain);
        }
    }
    Ok(true)
}

/// An unquoted word after the scope. Returns true if it used `quoted` as its filter value.
fn word<'a>(
    q: &mut Query,
    neg: bool,
    mut text: &'a str,
    quoted: Option<&'a str>,
    ctx: &ParseContext,
) -> Result<bool, ParseError> {
    while let Some((i, colon)) = text.char_indices().find(|&(_, c)| c == ':' || c == '：') {
        let mut key = fold(&text[..i]);
        let mut value = &text[i + colon.len_utf8()..];
        match key.as_str() {
            "ext" | "size" | "modified" | "date" | "dm" => {
                let mut used = false;
                if let (true, Some(v)) = (value.is_empty(), quoted) {
                    (value, used) = (v, true);
                }
                if neg && key != "ext" {
                    q.warnings.push(format!("{key}: cannot be excluded"));
                } else if !value.is_empty() {
                    value_filter(q, neg, &key, value, ctx);
                }
                return Ok(used);
            }
            _ => {}
        }
        let custom = ctx.custom_filters.iter().find(|f| !key.is_empty() && fold(&f.keyword) == key);
        if let Some(name) = kinds::alias(&key).filter(|_| custom.is_none()) {
            key = name.into();
        }
        if key == "tag" && custom.is_none() {
            let (value, used) = match (value.is_empty(), quoted) {
                (true, Some(v)) => (v, true),
                _ => (value, false),
            };
            if neg {
                q.warnings.push("tag: cannot be excluded".into());
            } else {
                let tags = q.filters.tags.get_or_insert_default();
                tags.extend(Some(fold(value.trim())).filter(|t| !t.is_empty()));
            }
            return Ok(used);
        }
        // Newer than custom filters: one with that name goes first, as for the aliases.
        let hidden = key == "hidden" && custom.is_none();
        let builtin = hidden
            || matches!(
                key.as_str(),
                "folder" | "dir" | "file" | "doc" | "pic" | "video" | "audio" | "app" | "recent" | "fav"
            );
        if !builtin && custom.is_none() {
            if i == 1 && is_drive(text) {
                q.warnings.push(format!("a drive or path scope must be the first word: {text}"));
            }
            name_term(q, neg, text);
            return Ok(false);
        }
        if neg {
            q.warnings.push(format!("{key}: cannot be excluded"));
            return Ok(false);
        }
        match key.as_str() {
            "folder" | "dir" => q.filters.dirs = Some(true),
            "file" => q.filters.dirs = Some(false),
            "app" => q.filters.app = true,
            "recent" => q.filters.recent = true,
            "hidden" if hidden => q.filters.hidden = true,
            "fav" => q.filters.favorite = true,
            name => match (kinds::builtin(name), custom) {
                (Some(exts), _) => {
                    add_exts(&mut q.filters.exts, exts.iter().copied());
                    q.filters.inside = true;
                }
                (None, Some(f)) => custom_filter(q, f)?,
                (None, None) => {}
            },
        }
        text = value;
    }
    if text.contains(['\\', '/']) {
        if neg {
            q.warnings.push(format!("paths cannot be excluded: {text}"));
        } else {
            path_term(q, text);
        }
    } else {
        name_term(q, neg, text);
    }
    Ok(false)
}

/// A single name: `*.ext` becomes an extension filter, other wildcards a glob.
fn name_term(q: &mut Query, neg: bool, text: &str) {
    if !text.contains(['*', '?']) {
        return push(q, neg, text, TermKind::Plain);
    }
    if let Some(ext) = text.strip_prefix("*.") {
        let simple = !ext.split('.').any(str::is_empty) && !ext.contains(['*', '?', ':', '\\', '/']);
        if simple && !neg {
            q.filters.inside = true;
            return add_exts(&mut q.filters.exts, [ext]);
        }
    }
    push(q, neg, text, TermKind::Glob);
}

/// `work\client\note`.
fn path_term(q: &mut Query, text: &str) {
    let mut dirs: Vec<&str> = text.split(['\\', '/']).filter(|c| !c.is_empty() && *c != ".").collect();
    let mut name = if text.ends_with(['\\', '/']) { "" } else { dirs.pop().unwrap_or("") };
    if dirs.is_empty() {
        return name_term(q, false, name);
    }
    if name.contains(['*', '?']) {
        name_term(q, false, name);
        name = "";
    }
    let dirs = dirs.into_iter().map(fold).collect();
    q.terms.push(Term { text: fold(name), kind: TermKind::Path { dirs } });
}

fn add_exts<'a>(list: &mut Vec<String>, exts: impl IntoIterator<Item = &'a str>) {
    for e in exts {
        let e = fold(e.trim_start_matches(['*', '.']));
        if !e.is_empty() && !list.contains(&e) {
            list.push(e);
        }
    }
}

fn custom_filter(q: &mut Query, f: &CustomFilter) -> Result<(), ParseError> {
    add_exts(&mut q.filters.exts, f.exts.iter().map(String::as_str));
    q.filters.inside |= !f.exts.is_empty();
    q.filters.dirs = f.dirs.or(q.filters.dirs);
    for folder in &f.folders {
        let path = folder.replace('/', r"\");
        let Some((root, comps)) = split_abs(&path) else {
            return Err(ParseError(format!("{}: folder is not absolute: {folder}", f.keyword)));
        };
        let dir = match make_scope(root, &comps) {
            Scope::Dir(d) => d,
            Scope::Drive(d) => format!("{d}:"),
            Scope::Global => continue,
        };
        if !q.within.contains(&dir) {
            q.within.push(dir);
        }
    }
    Ok(())
}

/// `ext:`, `size:` and the date filters. A bad value is reported and ignored.
fn value_filter(q: &mut Query, neg: bool, key: &str, value: &str, ctx: &ParseContext) {
    let ok = match key {
        "ext" => {
            let good = value
                .split([';', ','])
                .map(|e| e.trim().trim_start_matches(['*', '.']))
                .filter(|e| !e.is_empty() && !e.contains(['*', '?', '\\', '/', ':']));
            let list = if neg { &mut q.filters.not_exts } else { &mut q.filters.exts };
            let mut any = false;
            add_exts(list, good.inspect(|_| any = true));
            any
        }
        "size" => size_range(value).is_some_and(|r| narrow(&mut q.filters.size, r)),
        _ => date_range(value, ctx).is_some_and(|r| narrow(&mut q.filters.modified, r)),
    };
    if !ok {
        q.warnings.push(format!("ignored {key}:{value}"));
    }
}

/// Intersects with an earlier range; refuses a range that would leave nothing.
fn narrow<T: Ord + Copy>(slot: &mut Option<(T, T)>, (lo, hi): (T, T)) -> bool {
    let (lo, hi) = slot.map_or((lo, hi), |(a, b)| (lo.max(a), hi.min(b)));
    if lo > hi {
        return false;
    }
    *slot = Some((lo, hi));
    true
}

fn comparison(v: &str) -> (&str, &str) {
    for op in [">=", "<=", ">", "<", "="] {
        if let Some(rest) = v.strip_prefix(op) {
            return (op, rest);
        }
    }
    ("", v)
}

/// Bytes in `10`, `1.5gb`, `200KB`; the unit defaults to MB.
fn bytes(v: &str) -> Option<u64> {
    let v = v.to_ascii_lowercase();
    let at = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
    let (number, unit) = v.split_at(at);
    let shift = match unit {
        "b" => 0,
        "kb" => 10,
        "" | "mb" => 20,
        "gb" => 30,
        "tb" => 40,
        _ => return None,
    };
    // The float to integer cast saturates.
    Some((number.parse::<f64>().ok()? * (1u64 << shift) as f64).round() as u64)
}

/// A bare size (`size:10mb`) means "about": within 10 % either way, because exact byte counts are
/// useless to type. `=10mb` is exact. Reversed range ends are swapped.
fn size_range(v: &str) -> Option<(u64, u64)> {
    if v.eq_ignore_ascii_case("empty") {
        return Some((0, 0));
    }
    if let Some((a, b)) = v.split_once("..") {
        if a.is_empty() && b.is_empty() {
            return None;
        }
        let lo = if a.is_empty() { 0 } else { bytes(a)? };
        let hi = if b.is_empty() { u64::MAX } else { bytes(b)? };
        return Some((lo.min(hi), lo.max(hi)));
    }
    let (op, rest) = comparison(v);
    let n = bytes(rest)?;
    Some(match op {
        ">" => (n.saturating_add(1), u64::MAX),
        ">=" => (n, u64::MAX),
        "<" => (0, n.checked_sub(1)?),
        "<=" => (0, n),
        "=" => (n, n),
        _ => (n - n / 10, n.saturating_add(n / 10)),
    })
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// First day of the month `months` after January of year 0.
fn month_start(months: i64) -> i64 {
    days_from_civil(months.div_euclid(12), months.rem_euclid(12) + 1, 1)
}

/// Current time and offset, clamped so that the arithmetic below cannot overflow.
fn clock(ctx: &ParseContext) -> (i64, i64) {
    let now = ctx.now.clamp(-100_000_000_000, 100_000_000_000);
    (now, i64::from(ctx.utc_offset).clamp(-DAY, DAY))
}

/// A calendar period in local time (`today`, `week`, `2026-07`), as inclusive Unix seconds.
fn period(v: &str, ctx: &ParseContext) -> Option<(i64, i64)> {
    let (now, offset) = clock(ctx);
    let today = (now + offset).div_euclid(DAY);
    let (y, m, _) = civil_from_days(today);
    // First day and the day after the last one.
    let (from, to) = match v.to_ascii_lowercase().as_str() {
        "today" => (today, today + 1),
        "yesterday" => (today - 1, today),
        "week" => {
            // 1970-01-01 was a Thursday.
            let monday = today - (today + 3).rem_euclid(7);
            (monday, monday + 7)
        }
        "month" => (month_start(y * 12 + m - 1), month_start(y * 12 + m)),
        "year" => (days_from_civil(y, 1, 1), days_from_civil(y + 1, 1, 1)),
        date => {
            let mut parts = date.split('-');
            let mut number = |len: std::ops::RangeInclusive<usize>| match parts.next() {
                None => Some(None),
                Some(p) if len.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()) => {
                    p.parse::<i64>().ok().map(Some)
                }
                Some(_) => None,
            };
            let year = number(4..=4)??;
            let month = number(1..=2)?;
            let day = number(1..=2)?;
            if parts.next().is_some() {
                return None;
            }
            match (month, day) {
                (None, _) => (days_from_civil(year, 1, 1), days_from_civil(year + 1, 1, 1)),
                (Some(m), day) => {
                    if !(1..=12).contains(&m) {
                        return None;
                    }
                    let first = month_start(year * 12 + m - 1);
                    let next = month_start(year * 12 + m);
                    match day {
                        None => (first, next),
                        Some(d) if (1..=next - first).contains(&d) => (first + d - 1, first + d),
                        Some(_) => return None,
                    }
                }
            }
        }
    };
    Some((from * DAY - offset, to * DAY - offset - 1))
}

/// Start of "within the last N": `7d 12h 2w 3m 1y`. Months and years are calendar steps.
fn since(v: &str, ctx: &ParseContext) -> Option<i64> {
    let unit = v.chars().last()?;
    let number = &v[..v.len() - unit.len_utf8()];
    if number.is_empty() || number.len() > 5 || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: i64 = number.parse().ok()?;
    let (now, offset) = clock(ctx);
    let seconds = match unit.to_ascii_lowercase() {
        'h' => 3600,
        'd' => DAY,
        'w' => 7 * DAY,
        u @ ('m' | 'y') => {
            let local = now + offset;
            let (y, m, d) = civil_from_days(local.div_euclid(DAY));
            let target = y * 12 + m - 1 - n * if u == 'y' { 12 } else { 1 };
            let first = month_start(target);
            let day = first + d.min(month_start(target + 1) - first) - 1;
            return Some(day * DAY + local.rem_euclid(DAY) - offset);
        }
        _ => return None,
    };
    Some(now - n * seconds)
}

fn date_range(v: &str, ctx: &ParseContext) -> Option<(i64, i64)> {
    if let Some((a, b)) = v.split_once("..") {
        return match (a.is_empty(), b.is_empty()) {
            (true, true) => None,
            (false, true) => Some((period(a, ctx)?.0, i64::MAX)),
            (true, false) => Some((i64::MIN, period(b, ctx)?.1)),
            (false, false) => {
                let (a, b) = (period(a, ctx)?, period(b, ctx)?);
                Some((a.0.min(b.0), a.1.max(b.1)))
            }
        };
    }
    let (op, rest) = comparison(v);
    if op.is_empty() {
        return period(rest, ctx).or_else(|| Some((since(rest, ctx)?, i64::MAX)));
    }
    let (start, end) = period(rest, ctx)?;
    Some(match op {
        ">" => (end + 1, i64::MAX),
        ">=" => (start, i64::MAX),
        "<" => (i64::MIN, start - 1),
        "<=" => (i64::MIN, end),
        _ => (start, end),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Filters;

    const MB: u64 = 1 << 20;
    const KB: u64 = 1 << 10;
    const MAX: u64 = u64::MAX;

    fn custom(keyword: &str, exts: &[&str], dirs: Option<bool>, folders: &[&str]) -> CustomFilter {
        let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
        CustomFilter { keyword: keyword.into(), exts: own(exts), dirs, folders: own(folders) }
    }

    /// Thursday 2026-07-16 01:30 local time at UTC+5, i.e. still the 15th in UTC.
    fn ctx() -> ParseContext {
        ParseContext {
            custom_filters: vec![
                custom("src", &[".RS", "toml"], Some(false), &[]),
                custom("work", &[], None, &["E:/Work/"]),
                custom("root", &[], None, &["d:\\"]),
                custom("two", &["md"], None, &["C:\\a", "C:\\b"]),
                custom("bad", &[], None, &["relative"]),
            ],
            now: at(2026, 7, 16) + 5400 - 18_000,
            utc_offset: 18_000,
        }
    }

    fn at(y: i64, m: i64, d: i64) -> i64 {
        days_from_civil(y, m, d) * DAY
    }

    /// Local midnight in the test zone.
    fn local(y: i64, m: i64, d: i64) -> i64 {
        at(y, m, d) - 18_000
    }

    fn run(input: &str) -> Query {
        parse(input, &ctx()).unwrap_or_else(|e| panic!("{input:?}: {e:?}"))
    }

    /// Compact rendering: scope, then terms (`p:` phrase, `g:` glob, `[a,b]/` path, `-` negative).
    fn show(q: &Query) -> String {
        let scope = match &q.scope {
            Scope::Global => "*".to_string(),
            Scope::Drive(d) => format!("{d}:"),
            Scope::Dir(d) => format!("<{d}>"),
        };
        let term = |t: &Term| match &t.kind {
            TermKind::Plain => t.text.clone(),
            TermKind::Phrase => format!("p:{}", t.text),
            TermKind::Glob => format!("g:{}", t.text),
            TermKind::Path { dirs } => format!("[{}]/{}", dirs.join(","), t.text),
        };
        let mut out = vec![scope];
        out.extend(q.terms.iter().map(term));
        out.extend(q.negatives.iter().map(|t| format!("-{}", term(t))));
        out.join("|")
    }

    fn check(cases: &[(&str, &str)]) {
        for (input, want) in cases {
            let q = run(input);
            assert_eq!(show(&q), *want, "{input:?}");
            assert!(q.warnings.is_empty(), "{input:?}: {:?}", q.warnings);
        }
    }

    #[test]
    fn tokens_quotes_negatives() {
        check(&[
            ("", "*"),
            ("  \t ", "*"),
            ("Repo  Note", "*|repo|note"),
            ("\"My Projects\" x", "*|p:my projects|x"),
            ("\"unclosed phrase -x", "*|p:unclosed phrase -x"),
            ("\"\"", "*"),
            ("a\"b c\"d", "*|a|p:b c|d"),
            ("-temp keep", "*|keep|-temp"),
            ("-\"Old Copy\"", "*|-p:old copy"),
            ("-*.BAK", "*|-g:*.bak"),
            ("-", "*|-"),
            ("- a", "*|-|a"),
            ("well-known", "*|well-known"),
            ("--x", "*|--x"),
        ]);
        assert!(run("").is_blank());
        assert!(!run("a").is_blank());
    }

    #[test]
    fn scopes() {
        check(&[
            ("E:", "E:"),
            ("e:\\", "E:"),
            ("E:/", "E:"),
            ("E:repo", "E:|repo"),
            ("e:Repo x", "E:|repo|x"),
            ("E: repo", "E:|repo"),
            ("E:\\ repo", "E:|repo"),
            ("E:work\\client", "E:|[work]/client"),
            ("E:*.pdf", "E:"),
            ("E:\"my repo\"", "E:|p:my repo"),
            // Incomplete last component.
            ("E:\\Proj", "E:|proj"),
            ("E:\\a\\Proj", "<E:\\a>|proj"),
            ("E:\\Projects\\", "<E:\\Projects>"),
            ("E:\\Projects repo", "<E:\\Projects>|repo"),
            ("E:/Projects/Sub/ x", "<E:\\Projects\\Sub>|x"),
            ("\"E:\\My Projects\" repo", "<E:\\My Projects>|repo"),
            ("\"E:\\My Projects\"", "<E:\\My Projects>"),
            ("\"E:\\My Proj", "E:|my proj"),
            ("\"E:\\A B\\C d", "<E:\\A B>|c d"),
            ("\"E:repo\"", "*|p:e:repo"),
            ("E:\\\\a\\\\.\\b\\..\\c\\\\ x", "<E:\\a\\c>|x"),
            ("E:\\..\\..\\a x", "<E:\\a>|x"),
            ("E:\\a\\..", "E:"),
            ("E:\\a\\*.pdf", "<E:\\a>"),
            ("E:\\a\\re?o x", "<E:\\a>|g:re?o|x"),
            ("\\\\server\\share repo", "<\\\\server\\share>|repo"),
            ("\\\\server\\share", "<\\\\server\\share>"),
            ("//server/share/", "<\\\\server\\share>"),
            ("\\\\server\\share\\sub", "<\\\\server\\share>|sub"),
            ("\\\\server\\share\\sub x", "<\\\\server\\share\\sub>|x"),
            ("\\\\server\\share\\..\\.. x", "<\\\\server\\share>|x"),
            ("\"\\\\nas\\My Share\" x", "<\\\\nas\\My Share>|x"),
            ("\\\\?\\E:\\a x", "<E:\\a>|x"),
            ("\\\\?\\UNC\\s\\h x", "<\\\\s\\h>|x"),
            ("\\\\", "*"),
            ("\\\\server\\", "*"),
            // Not a scope.
            ("1: x", "*|1:|x"),
            ("E：repo", "*|e：repo"),
        ]);
        assert_eq!(run("E:ext:\"rs\" a").filters.exts, ["rs"]);
        assert_eq!(show(&run("E:ext:\"rs\" a")), "E:|a");
        assert_eq!(run("E:*.pdf").filters.exts, ["pdf"]);
        assert_eq!(run("E:folder:").filters.dirs, Some(true));
        for later in ["repo E:", "-E:", "folder: E:\\x"] {
            let q = run(later);
            assert_eq!(q.scope, Scope::Global);
            assert_eq!(q.warnings.len(), 1, "{later}");
        }
    }

    #[test]
    fn malformed_unc_errors_instead_of_broadening() {
        for s in ["\\\\ repo", "\\\\server repo", "\\\\.\\pipe x", "\\\\?\\ x", "\\\\..\\a x", "bad: x"] {
            let r = parse(s, &ctx());
            assert!(r.is_err(), "{s:?}: {r:?}");
        }
    }

    #[test]
    fn relative_paths() {
        check(&[
            ("work\\client\\note", "*|[work,client]/note"),
            ("Work/Client/Note", "*|[work,client]/note"),
            ("work\\", "*|[work]/"),
            ("\\note", "*|note"),
            ("a x\\\\.\\y", "*|a|[x]/y"),
            ("a \\", "*|a"),
            ("src\\*.rs", "*|[src]/"),
            ("src\\a*", "*|g:a*|[src]/"),
        ]);
        assert_eq!(run("src\\*.rs").filters.exts, ["rs"]);
        let q = run("a -x\\y");
        assert_eq!((show(&q).as_str(), q.warnings.len()), ("*|a", 1));
    }

    #[test]
    fn filters() {
        let f = |s: &str| run(s).filters;
        let d = Filters::default;
        let exts = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let cases: Vec<(&str, Filters)> = vec![
            ("folder:", Filters { dirs: Some(true), ..d() }),
            ("DIR:", Filters { dirs: Some(true), ..d() }),
            ("file:", Filters { dirs: Some(false), ..d() }),
            ("folder：", Filters { dirs: Some(true), ..d() }),
            ("app:", Filters { app: true, ..d() }),
            ("recent:", Filters { recent: true, ..d() }),
            ("hidden:", Filters { hidden: true, ..d() }),
            ("fav:", Filters { favorite: true, ..d() }),
            ("tag:", Filters { tags: Some(vec![]), ..d() }),
            ("tag:Work tag:\"Client A\"", Filters { tags: Some(exts(&["work", "client a"])), ..d() }),
            ("doc:", Filters { exts: exts(kinds::DOC), inside: true, ..d() }),
            ("pic:", Filters { exts: exts(kinds::PIC), inside: true, ..d() }),
            ("video:", Filters { exts: exts(kinds::VIDEO), inside: true, ..d() }),
            ("audio:", Filters { exts: exts(kinds::AUDIO), inside: true, ..d() }),
            ("ext:rs;toml,.MD;;rs", Filters { exts: exts(&["rs", "toml", "md"]), ..d() }),
            ("ext:\"tar.gz\"", Filters { exts: exts(&["tar.gz"]), ..d() }),
            ("ext:", d()),
            ("size:", d()),
            ("-ext:tmp;log", Filters { not_exts: exts(&["tmp", "log"]), ..d() }),
            ("*.PDF *.tar.gz", Filters { exts: exts(&["pdf", "tar.gz"]), inside: true, ..d() }),
            ("src:", Filters { exts: exts(&["rs", "toml"]), inside: true, dirs: Some(false), ..d() }),
        ];
        for (input, want) in cases {
            assert_eq!(f(input), want, "{input:?}");
        }
        check(&[
            ("folder:repo", "*|repo"),
            ("folder:doc:repo", "*|repo"),
            ("Foo:Bar", "*|foo:bar"),
            ("http://x/y", "*|http://x/y"),
            ("-foo:bar", "*|-foo:bar"),
            ("*.", "*|g:*."),
            ("a*b ?x *.p?f", "*|g:a*b|g:?x|g:*.p?f"),
            ("size：>1mb", "*"),
        ]);
        for (input, warned) in
            [("-folder:", 1), ("-size:1", 1), ("ext:*", 1), ("size:abc", 1), ("dm:soon", 1), ("ext:;", 1)]
        {
            let q = run(input);
            assert_eq!(q.warnings.len(), warned, "{input}");
            assert_eq!(q.filters, d(), "{input}");
        }
    }

    #[test]
    fn custom_folders() {
        let cases: [(&str, &str, &[&str]); 5] = [
            ("work:x", "*|x", &["E:\\Work"]),
            ("root:", "*", &["D:"]),
            ("C: work:", "C:", &["E:\\Work"]),
            ("work: work:", "*", &["E:\\Work"]),
            ("two: x", "*|x", &["E:\\A", "E:\\B"]),
        ];
        for (input, shown, within) in cases {
            let q = run(input);
            assert_eq!((show(&q).as_str(), q.within.len()), (shown, within.len()), "{input}");
            if !input.starts_with("two") {
                assert_eq!(q.within, within, "{input}");
            }
            assert!(q.warnings.is_empty() && !q.is_blank(), "{input}");
        }
    }

    #[test]
    fn sizes() {
        let cases = [
            (">10mb", (10 * MB + 1, MAX)),
            (">=10MB", (10 * MB, MAX)),
            ("<1kb", (0, KB - 1)),
            ("<=1Kb", (0, KB)),
            ("=5b", (5, 5)),
            ("=1.5gb", (3 << 29, 3 << 29)),
            ("=1tb", (1 << 40, 1 << 40)),
            ("=2", (2 * MB, 2 * MB)),
            ("10mb..1gb", (10 * MB, 1 << 30)),
            ("1gb..10mb", (10 * MB, 1 << 30)),
            ("10..20mb", (10 * MB, 20 * MB)),
            ("10mb..", (10 * MB, MAX)),
            ("..5kb", (0, 5 * KB)),
            ("10mb", (9 * MB, 11 * MB)),
            ("empty", (0, 0)),
            (">99999999999999999999999tb", (MAX, MAX)),
        ];
        for (v, want) in cases {
            assert_eq!(run(&format!("size:{v}")).filters.size, Some(want), "{v}");
        }
        for v in ["..", "<0", "-1", "1e3", "1..x", "mb", "1pb", ">", "1.2.3"] {
            let q = run(&format!("size:{v}"));
            assert_eq!((q.filters.size, q.warnings.len()), (None, 1), "{v}");
        }
        assert_eq!(run("size:>1kb size:<2kb").filters.size, Some((KB + 1, 2 * KB - 1)));
        let q = run("size:>2kb size:<1kb");
        assert_eq!((q.filters.size, q.warnings.len()), (Some((2 * KB + 1, MAX)), 1));
    }

    #[test]
    fn civil_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        for z in (-800_000..800_000).step_by(13) {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
    }

    #[test]
    fn dates() {
        // Calendar period from the first local midnight up to the second.
        let span = |a: i64, b: i64| (a, b - 1);
        let day = |m, d| local(2026, m, d);
        let now = ctx().now;
        let cases = [
            ("today", span(day(7, 16), day(7, 17))),
            ("Yesterday", span(day(7, 15), day(7, 16))),
            ("week", span(day(7, 13), day(7, 20))),
            ("month", span(day(7, 1), day(8, 1))),
            ("year", span(day(1, 1), local(2027, 1, 1))),
            ("2026", span(day(1, 1), local(2027, 1, 1))),
            ("2026-07", span(day(7, 1), day(8, 1))),
            ("2026-12", span(day(12, 1), local(2027, 1, 1))),
            ("2026-07-15", span(day(7, 15), day(7, 16))),
            ("2024-02-29", span(local(2024, 2, 29), local(2024, 3, 1))),
            ("7d", (now - 7 * DAY, i64::MAX)),
            ("12h", (now - 12 * 3600, i64::MAX)),
            ("2w", (now - 14 * DAY, i64::MAX)),
            ("3m", (day(4, 16) + 5400, i64::MAX)),
            ("1y", (local(2025, 7, 16) + 5400, i64::MAX)),
            ("2026-01..2026-03", span(day(1, 1), day(4, 1))),
            ("2026-03..2026-01", span(day(1, 1), day(4, 1))),
            ("yesterday..today", span(day(7, 15), day(7, 17))),
            ("2026-06..", (day(6, 1), i64::MAX)),
            ("..2026-06", (i64::MIN, day(7, 1) - 1)),
            (">2026-06", (day(7, 1), i64::MAX)),
            (">=2026-06", (day(6, 1), i64::MAX)),
            ("<2026-06", (i64::MIN, day(6, 1) - 1)),
            ("<=2026-06", (i64::MIN, day(7, 1) - 1)),
            ("=2026-06", span(day(6, 1), day(7, 1))),
        ];
        for (v, want) in cases {
            for key in ["modified", "date", "dm"] {
                assert_eq!(run(&format!("{key}:{v}")).filters.modified, Some(want), "{v}");
            }
        }
        for v in ["2026-13", "2026-02-29", "26", "2026-07-15-1", "2026-", ">7d", "..", "d", "1x", "１d"] {
            let q = run(&format!("dm:{v}"));
            assert_eq!((q.filters.modified, q.warnings.len()), (None, 1), "{v}");
        }
        // Month end clamps: one month before 31 March is 28 February.
        let march = ParseContext { now: at(2026, 3, 31), ..Default::default() };
        let q = parse("dm:1m", &march).unwrap();
        assert_eq!(q.filters.modified, Some((at(2026, 2, 28), i64::MAX)));
        for now in [i64::MIN, i64::MAX] {
            let c = ParseContext { now, utc_offset: i32::MIN, ..Default::default() };
            for v in ["today", "week", "year", "99999y", "99999h", "99999m"] {
                parse(&format!("dm:{v}"), &c).unwrap();
            }
        }
    }

    #[test]
    fn long_input_is_cut_on_a_char_boundary() {
        let q = run(&"é".repeat(5000));
        assert_eq!(q.terms[0].text.chars().count(), MAX_CHARS);
    }

    #[test]
    fn fuzz() {
        const FRAGMENTS: &[&str] = &[
            " ",
            " ",
            " ",
            "\"",
            "-",
            ":",
            "：",
            "\\",
            "/",
            ".",
            "..",
            "*",
            "?",
            ";",
            ",",
            "=",
            "<",
            ">",
            "E:",
            "c:",
            "\\\\",
            "?\\",
            "UNC\\",
            "server",
            "share",
            "ext",
            "size",
            "dm",
            "date",
            "modified",
            "folder",
            "file",
            "doc",
            "app",
            "recent",
            "fav",
            "src",
            "work",
            "root",
            "two",
            "bad",
            "today",
            "week",
            "month",
            "year",
            "empty",
            "mb",
            "gb",
            "b",
            "d",
            "h",
            "m",
            "y",
            "w",
            "0",
            "1",
            "9",
            "2026",
            "-07",
            "99999999999999999999",
            "é",
            "İ",
            "日本",
            "\u{3000}",
            "\0",
        ];
        let c = ctx();
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut input = String::new();
        let (mut ok, mut err) = (0, 0);
        for round in 0..220_000 {
            input.clear();
            let parts = if round % 1000 == 0 { 700 } else { next(14) };
            for _ in 0..parts {
                if next(8) == 0 {
                    input.extend(char::from_u32(next(0x11_0000) as u32));
                } else {
                    input.push_str(FRAGMENTS[next(FRAGMENTS.len() as u64) as usize]);
                }
            }
            let Ok(q) = parse(&input, &c) else {
                err += 1;
                continue;
            };
            ok += 1;
            for t in q.terms.iter().chain(&q.negatives) {
                match &t.kind {
                    TermKind::Path { dirs } => {
                        assert!(!dirs.is_empty() && dirs.iter().all(|d| !d.is_empty()), "{input:?}")
                    }
                    _ => assert!(!t.text.is_empty(), "{input:?}"),
                }
                assert_eq!(fold(&t.text), t.text, "{input:?}");
            }
            assert!(q.negatives.iter().all(|t| !matches!(t.kind, TermKind::Path { .. })), "{input:?}");
            match &q.scope {
                Scope::Dir(d) => assert!(!d.ends_with('\\') && !d.contains('/'), "{input:?} {d}"),
                Scope::Drive(d) => assert!(d.is_ascii_uppercase(), "{input:?}"),
                Scope::Global => {}
            }
            // A drive or path typed first never ends up searching everywhere.
            let head = input.trim_start();
            if head.starts_with("E:") {
                assert_ne!(q.scope, Scope::Global, "{input:?}");
            }
            assert!(q.filters.size.is_none_or(|(a, b)| a <= b), "{input:?}");
            assert!(q.filters.modified.is_none_or(|(a, b)| a <= b), "{input:?}");
            let exts = q.filters.exts.iter().chain(&q.filters.not_exts);
            assert!(exts.into_iter().all(|e| !e.is_empty() && !e.starts_with('.')), "{input:?}");
        }
        assert!(ok > 100_000 && err > 0, "{ok} ok, {err} errors");
    }

    #[test]
    fn other_words_for_the_kinds() {
        let exts = |text: &str, ctx: &ParseContext| parse(text, ctx).unwrap().filters.exts;
        let plain = ParseContext::default();
        for (word, kind) in
            [("image", "pic"), ("Images", "pic"), ("img", "pic"), ("videos", "video"), ("music", "audio")]
        {
            assert_eq!(exts(&format!("{word}:"), &plain), exts(&format!("{kind}:"), &plain), "{word}");
        }
        assert!(!exts("video:", &plain).contains(&"ts".to_string()), "TypeScript");
        // A filter of the user with that name goes first.
        let custom_filters = vec![CustomFilter {
            keyword: "image".into(),
            exts: vec!["iso".into()],
            dirs: None,
            folders: vec![],
        }];
        assert_eq!(exts("image: disk", &ParseContext { custom_filters, ..Default::default() }), ["iso"]);
        assert_eq!(parse("image", &plain).unwrap().terms.len(), 1, "without the colon it is a word");
        let custom_filters = vec![CustomFilter {
            keyword: "hidden".into(),
            exts: vec!["x".into()],
            dirs: None,
            folders: vec![],
        }];
        let own = parse("hidden: a", &ParseContext { custom_filters, ..Default::default() }).unwrap();
        assert!(!own.filters.hidden && own.filters.exts == ["x"]);
    }
}
