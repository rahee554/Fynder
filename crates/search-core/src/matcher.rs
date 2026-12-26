//! Name matching and scoring. Owner: SF-03. Called in the engine's hot loop: no allocation.
//!
//! Tiers (docs/SEARCH.md): exact > prefix > word boundary > substring > fuzzy. Frequent use alone
//! orders items within a tier. Only an item picked before for the same search may pass one tier.
use crate::pinyin;
use crate::query::TermKind;

pub const TIER_EXACT: i32 = 10_000;
pub const TIER_PREFIX: i32 = 8_000;
pub const TIER_WORD: i32 = 6_000;
pub const TIER_SUBSTR: i32 = 4_000;
pub const TIER_FUZZY: i32 = 1_000;
/// Largest usage/favorite bonus: more than one tier, clearly less than two.
pub const MAX_BONUS: i32 = 2_600;

/// Folded needle prepared once per query.
#[derive(Clone, Debug)]
pub struct Needle {
    pub text: Vec<u8>,
    /// Characters present in `text`, see [`char_mask`].
    pub mask: u32,
}

impl Needle {
    pub fn new(folded: &str) -> Self {
        Needle { text: folded.as_bytes().to_vec(), mask: char_mask(folded.as_bytes()) }
    }
}

/// The bit of [`char_mask`] for any non-ASCII byte.
pub const MASK_NON_ASCII: u32 = 1 << 29;

/// Set of characters in a folded name: bits 0–25 `a`–`z`, 26 digits, 27 space `-` `_` `.`,
/// 28 other ASCII, 29 non-ASCII. `needle.mask & !name_mask != 0` proves that a name cannot contain
/// the needle, not even as a subsequence.
#[inline]
pub fn char_mask(folded: &[u8]) -> u32 {
    folded.iter().fold(0, |m, &b| {
        m | 1
            << match b {
                b'a'..=b'z' => b - b'a',
                b'0'..=b'9' => 26,
                b' ' | b'-' | b'_' | b'.' => 27,
                0..=0x7F => 28,
                _ => MASK_NON_ASCII.trailing_zeros() as u8,
            }
    })
}

/// Room for the length preference inside a tier.
const LEN_SPAN: i32 = 999;
/// Longest needle, in characters, that is matched as an abbreviation.
const MAX_FUZZY_CHARS: usize = 64;

/// Shorter names score higher: smooth, monotonic and below [`LEN_SPAN`] for any non-empty name.
#[inline]
pub(crate) fn len_bonus(len: usize) -> i32 {
    (LEN_SPAN as usize * 64 / (64 + len)) as i32
}

#[inline]
fn is_separator(b: u8) -> bool {
    matches!(b, b' ' | b'-' | b'_' | b'.' | b'(' | b'[')
}

#[inline]
fn char_len(lead: u8) -> usize {
    match lead {
        0xF0.. => 4,
        0xE0.. => 3,
        0xC0.. => 2,
        _ => 1,
    }
}

#[inline]
fn is_continuation(b: u8) -> bool {
    b & 0xC0 == 0x80
}

/// The character starting at `i`, if the bytes there are valid UTF-8.
fn char_at(s: &[u8], i: usize) -> Option<char> {
    let end = i + char_len(*s.get(i)?);
    std::str::from_utf8(s.get(i..end)?).ok()?.chars().next()
}

/// Does a word start at byte `p`: after a separator, at a digit/letter change or a camelCase hump.
pub(crate) fn is_boundary(folded: &[u8], orig: &[u8], p: usize) -> bool {
    if p == 0 {
        return true;
    }
    let (Some(&prev), Some(&cur)) = (folded.get(p - 1), folded.get(p)) else { return false };
    if is_continuation(cur) {
        return false;
    }
    let letter = |b: u8| b.is_ascii_alphabetic() || b >= 0x80;
    if is_separator(prev) || (prev.is_ascii_digit() && letter(cur)) || (letter(prev) && cur.is_ascii_digit())
    {
        return true;
    }
    let (Some(&before), Some(&here)) = (orig.get(p - 1), orig.get(p)) else { return false };
    if before < 0x80 && here < 0x80 {
        // `fooBar`, and the last capital of an acronym: `HTMLParser`.
        return here.is_ascii_uppercase()
            && (before.is_ascii_lowercase()
                || (before.is_ascii_uppercase() && orig.get(p + 1).is_some_and(u8::is_ascii_lowercase)));
    }
    let mut start = p - 1;
    while start > 0 && is_continuation(orig[start]) {
        start -= 1;
    }
    char_at(orig, p).is_some_and(char::is_uppercase) && char_at(orig, start).is_some_and(char::is_lowercase)
}

/// The first occurrence at or after `pos` (itself a hit) that starts a word, else `pos`; the flag
/// says whether a word start was found.
fn best_occurrence(folded: &[u8], orig: &[u8], pos: usize, needle: &[u8]) -> (usize, bool) {
    if is_boundary(folded, orig, pos) {
        return (pos, true);
    }
    let Some(&first) = needle.first() else { return (pos, false) };
    let mut from = pos.saturating_add(1);
    while let Some(rest) = folded.get(from..) {
        let Some(i) = memchr::memchr(first, rest) else { break };
        let p = from + i;
        if rest[i..].starts_with(needle) && is_boundary(folded, orig, p) {
            return (p, true);
        }
        from = p + 1;
    }
    (pos, false)
}

/// Score of a contiguous match of `needle_len` bytes at `pos`. `orig` is the unfolded name (same
/// length as `folded`) and is only used to see camelCase boundaries. Best-boundary search over
/// later occurrences is the callee's job.
pub fn score_substring(folded: &[u8], orig: &[u8], pos: usize, needle: &Needle) -> i32 {
    let (len, n) = (folded.len(), needle.text.len());
    let short = len_bonus(len);
    if pos == 0 {
        if n == len {
            return TIER_EXACT + LEN_SPAN + 1;
        }
        // The whole stem: what follows is the last extension.
        let stem = folded.get(n) == Some(&b'.') && memchr::memchr(b'.', &folded[n + 1..]).is_none();
        return if stem { TIER_EXACT + short } else { TIER_PREFIX + short };
    }
    let tier = if best_occurrence(folded, orig, pos, &needle.text).1 { TIER_WORD } else { TIER_SUBSTR };
    tier + short
}

/// Score of the needles as neighbours in their order, with nothing but separators between them: `rust
/// projects` is the whole name `Rust-Projects` and the start of `Rust Projects 2026`.
pub fn score_run<'n>(
    folded: &[u8],
    orig: &[u8],
    mut needles: impl Iterator<Item = &'n Needle> + Clone,
) -> Option<i32> {
    let first = needles.next()?;
    let mut best: Option<i32> = None;
    for pos in memchr::memmem::find_iter(folded, &first.text) {
        let mut end = pos + first.text.len();
        let joined = needles.clone().all(|n| {
            // A needle may start with a separator itself: `.pdf`.
            while !folded[end..].starts_with(&n.text) {
                match folded.get(end) {
                    Some(&b) if is_separator(b) => end += 1,
                    _ => return false,
                }
            }
            end += n.text.len();
            true
        });
        if !joined {
            continue;
        }
        let short = len_bonus(folded.len());
        let stem = folded.get(end) == Some(&b'.') && memchr::memchr(b'.', &folded[end + 1..]).is_none();
        let score = match pos {
            0 if end == folded.len() => TIER_EXACT + LEN_SPAN + 1,
            0 if stem => TIER_EXACT + short,
            0 => TIER_PREFIX + short,
            _ if is_boundary(folded, orig, pos) => TIER_WORD + short,
            _ => TIER_SUBSTR + short,
        };
        best = best.max(Some(score));
    }
    best
}

/// Shorter needles are too close to too many words.
const MIN_TYPO: usize = 4;

/// Is `word` the start of `text` but for one wrong, missing, extra or swapped letter?
fn one_off(text: &[u8], word: &[u8]) -> bool {
    let same = text.iter().zip(word).take_while(|(a, b)| a == b).count();
    let (text, word) = (&text[same..], &word[same..]);
    let ends = |rest: &[u8]| rest.first().is_none_or(|&b| is_separator(b));
    let after = |rest: Option<&[u8]>, wanted: &[u8]| rest.is_some_and(|r| r.starts_with(wanted));
    match word {
        [] => true,
        // With the last letter wrong or too many, the word has to end there too.
        [_] => ends(text) || text.get(1..).is_some_and(ends) || after(text.get(1..), word),
        [a, b, rest @ ..] => {
            after(text.get(1..), &word[1..])
                || after(text.get(1..), word)
                || text.starts_with(&word[1..])
                || (text.starts_with(&[*b, *a]) && after(text.get(2..), rest))
        }
    }
}

/// A word of the name that the needle misses by one letter (`rsut`, `rusf`, `rst` + `t`). `mask`:
/// [`char_mask`] of the name. Where the word starts, and a score below every real match.
pub fn score_typo(folded: &[u8], orig: &[u8], mask: u32, needle: &Needle) -> Option<(usize, i32)> {
    let n = needle.text.len();
    if n < MIN_TYPO || (needle.mask & !mask).count_ones() > 1 {
        return None;
    }
    // One letter may be missing in the name.
    let last = (folded.len() + 1).checked_sub(n)?;
    let p = (0..=last.min(folded.len().saturating_sub(1)))
        .find(|&p| is_boundary(folded, orig, p) && one_off(&folded[p..], &needle.text))?;
    // Most people get the first letter right.
    let first = if folded.get(p) == needle.text.first() { 400 } else { 0 };
    Some((p, TIER_FUZZY + first + if p == 0 { 200 } else { 0 } + len_bonus(folded.len())))
}

/// First occurrence of the character `c` starting in `from..=last`.
#[inline]
fn find_char(folded: &[u8], c: &[u8], from: usize, last: usize) -> Option<usize> {
    let mut from = from;
    while from <= last {
        let p = from + memchr::memchr(c[0], folded.get(from..=last)?)?;
        if folded[p..].starts_with(c) {
            return Some(p);
        }
        from = p + 1;
    }
    None
}

/// Aligns the needle as a subsequence and scores it, writing each character's byte position.
///
/// A backward pass finds the latest position every character may take; the forward pass then prefers,
/// within that limit, continuing a run, then a word start, then the first occurrence.
///
/// Rejection threshold: a character that neither starts a word nor continues a run costs 1 point,
/// every whole word jumped over between two matched characters costs 2, and the match is dropped when
/// `2 * points > characters`. So `abc` does not match `a_long_boring_config` (`long` is skipped: 4 >
/// 3), while `pwsh` matches `PowerShell` (one inner letter: 2 <= 4).
fn align(folded: &[u8], orig: &[u8], needle: &[u8], at: &mut [usize; MAX_FUZZY_CHARS]) -> Option<i32> {
    if needle.len() < 2 || needle.len() > folded.len() {
        return None;
    }
    let mut chars = [(0usize, 0usize); MAX_FUZZY_CHARS];
    let (mut count, mut i) = (0, 0);
    while i < needle.len() {
        let end = (i + char_len(needle[i])).min(needle.len());
        *chars.get_mut(count)? = (i, end);
        count += 1;
        i = end;
    }

    let mut limit = folded.len();
    for k in (0..count).rev() {
        let c = &needle[chars[k].0..chars[k].1];
        loop {
            let p = memchr::memrchr(c[0], folded.get(..limit)?)?;
            let fits = p + c.len() <= limit && folded[p..].starts_with(c);
            limit = p;
            if fits {
                break;
            }
        }
        at[k] = limit;
    }

    let (mut cur, mut sum, mut points, mut gaps) = (0usize, 0i32, 0usize, 0usize);
    for k in 0..count {
        let c = &needle[chars[k].0..chars[k].1];
        let last = at[k] + c.len() - 1;
        let run = k > 0 && cur <= at[k] && folded[cur..].starts_with(c);
        let (p, word) = if run {
            (cur, is_boundary(folded, orig, cur))
        } else {
            let first = find_char(folded, c, cur, last)?;
            let mut next = Some(first);
            loop {
                match next {
                    Some(p) if is_boundary(folded, orig, p) => break (p, true),
                    Some(p) => next = find_char(folded, c, p + 1, last),
                    None => break (first, false),
                }
            }
        };
        sum += match (word, run) {
            (true, _) => 100,
            (false, true) => 80,
            (false, false) => 20,
        };
        points += usize::from(!word && !run);
        if k > 0 && !run {
            gaps += p - cur;
            points +=
                2 * (cur..p).filter(|&q| !is_separator(folded[q]) && is_boundary(folded, orig, q)).count();
        }
        at[k] = p;
        cur = p + c.len();
    }
    if 2 * points > count {
        return None;
    }
    let start = if at[0] == 0 { 200 } else { 0 };
    let score = sum / count as i32 * 18 + start + len_bonus(folded.len()) / 2 - gaps.min(200) as i32;
    Some(TIER_FUZZY + score.clamp(0, TIER_SUBSTR - TIER_FUZZY - 1))
}

/// Subsequence match for abbreviations (`vsc` -> `Visual Studio Code`). `None` when it does not match
/// or is too weak to be useful (threshold: see `align`), for needles shorter than 2 bytes or longer
/// than 64 characters. Linear in the name length in practice.
pub fn score_fuzzy(folded: &[u8], orig: &[u8], needle: &Needle) -> Option<i32> {
    align(folded, orig, &needle.text, &mut [0; MAX_FUZZY_CHARS])
}

/// Every needle must match, contiguously, by Pinyin or as an abbreviation; for short lists such as apps and
/// commands. The weakest needle decides the tier, the others only order within it. No needles: 0.
pub fn score_terms(folded: &[u8], orig: &[u8], needles: &[Needle]) -> Option<i32> {
    let mask = char_mask(folded);
    let (mut min, mut sum) = (i32::MAX, 0i64);
    for needle in needles {
        // A Chinese name lacks the letters that its Pinyin matches.
        if needle.mask & !mask != 0 && (mask & MASK_NON_ASCII == 0 || !pinyin::has_han(folded)) {
            return None;
        }
        let score = match memchr::memmem::find(folded, &needle.text) {
            Some(pos) => score_substring(folded, orig, pos, needle),
            None => {
                pinyin::score(folded, orig, &needle.text).or_else(|| score_fuzzy(folded, orig, needle))?
            }
        };
        min = min.min(score);
        sum += i64::from(score);
    }
    if needles.is_empty() {
        return Some(0);
    }
    let ceiling = [TIER_SUBSTR, TIER_WORD, TIER_PREFIX, TIER_EXACT]
        .into_iter()
        .find(|&t| min < t)
        .unwrap_or(TIER_EXACT + 2_000);
    let extra = (sum / needles.len() as i64) as i32 - min;
    Some((min + extra / 16).min(ceiling - 1))
}

/// The wildcard matcher; `literal(pattern_index, name_index)` reports matched literal bytes, the last
/// report per pattern index being the one of the successful match.
fn glob(pattern: &[u8], folded: &[u8], mut literal: impl FnMut(usize, usize)) -> bool {
    let next_char = |mut i: usize| {
        i += 1;
        while folded.get(i).is_some_and(|&b| is_continuation(b)) {
            i += 1;
        }
        i
    };
    let (mut p, mut i) = (0, 0);
    // After the last `*`: where the pattern resumes and where the name was.
    let mut star: Option<(usize, usize)> = None;
    while i < folded.len() {
        match pattern.get(p) {
            Some(b'*') => {
                p += 1;
                star = Some((p, i));
            }
            Some(b'?') => {
                p += 1;
                i = next_char(i);
            }
            Some(&b) if b == folded[i] => {
                literal(p, i);
                p += 1;
                i += 1;
            }
            _ => {
                let Some((resume, mark)) = star else { return false };
                let mark = next_char(mark);
                star = Some((resume, mark));
                p = resume;
                i = mark;
            }
        }
    }
    pattern.get(p..).is_some_and(|rest| rest.iter().all(|&b| b == b'*'))
}

/// `*`/`?` wildcard match over the whole folded name; linear time with one backtrack point.
pub fn glob_match(pattern: &[u8], folded: &[u8]) -> bool {
    glob(pattern, folded, |_, _| {})
}

/// Byte ranges of `original` (display text) to highlight for the query's terms, sorted, not
/// overlapping, on character boundaries. Not a hot path.
pub fn highlight(original: &str, terms: &[crate::query::Term]) -> Vec<(usize, usize)> {
    let folded = crate::text::fold(original);
    let (folded, orig) = (folded.as_bytes(), original.as_bytes());
    let mut ranges = Vec::new();
    for term in terms {
        let needle = term.text.as_bytes();
        if needle.is_empty() {
            continue;
        }
        if term.kind == TermKind::Glob {
            let mut at = vec![None; needle.len()];
            if glob(needle, folded, |p, i| at[p] = Some(i)) {
                ranges.extend(at.into_iter().flatten().map(|i| (i, i + 1)));
            }
        } else if let Some(pos) = memchr::memmem::find(folded, needle) {
            let pos = best_occurrence(folded, orig, pos, needle).0;
            ranges.push((pos, pos + needle.len()));
        } else if let Some(range) =
            pinyin::find(folded, orig, needle).filter(|_| term.kind == TermKind::Plain)
        {
            ranges.push(range);
        } else if term.kind != TermKind::Phrase {
            let mut at = [0; MAX_FUZZY_CHARS];
            if align(folded, orig, needle, &mut at).is_some() {
                ranges.extend(term.text.chars().zip(at).map(|(c, p)| (p, p + c.len_utf8())));
            }
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Term;
    use crate::text::fold;

    fn score(name: &str, query: &str) -> Option<i32> {
        score_terms(fold(name).as_bytes(), name.as_bytes(), &[Needle::new(&fold(query))])
    }

    fn fuzzy(name: &str, query: &str) -> Option<i32> {
        score_fuzzy(fold(name).as_bytes(), name.as_bytes(), &Needle::new(&fold(query)))
    }

    #[test]
    fn ranking_fixtures() {
        let long = format!("repo{}", "x".repeat(250));
        // (query, names in the expected order, best first)
        let table: &[(&str, &[&str])] = &[
            ("repo", &["repo", "repo.txt", "repository", "my-repo", "myrepo"]),
            ("repo", &["repo.rs", "repo.tar.gz", &long, "old (repo)", "xrepo", "r_e_p_o"]),
            ("bar", &["bar.c", "barn", "FooBar", "foobar"]),
            ("parser", &["HTMLParser", "xmlparser"]),
            ("2024", &["report2024", "a120245"]),
            ("cat", &["concat cat", "concat"]),
            ("отчёт", &["Отчёт", "ОТЧЁТ.docx", "мой отчёт", "мойотчёт"]),
            ("日本", &["日本.txt", "日本語のメモ", "旧日本"]),
            ("été", &["Été", "monÉté", "xxétéxx"]),
            ("vsc", &["vsc", "vscode", "Visual Studio Code"]),
            ("code", &["code.exe", "Code Helper", "Visual Studio Code", "Xcode", "c_o_d_e"]),
        ];
        for (query, names) in table {
            let scores: Vec<i32> =
                names.iter().map(|n| score(n, query).unwrap_or_else(|| panic!("{query} {n}"))).collect();
            assert!(scores.windows(2).all(|w| w[0] > w[1]), "{query}: {names:?} {scores:?}");
        }
    }

    #[test]
    fn abbreviations() {
        for (q, name) in [
            ("vsc", "Visual Studio Code"),
            ("ps", "PowerShell"),
            ("pwsh", "PowerShell"),
            ("gchr", "Google Chrome"),
            ("wrd", "Word"),
            ("np", "notepad++ portable"),
            ("мд", "Мои Документы"),
        ] {
            let s = fuzzy(name, q).unwrap_or_else(|| panic!("{q} {name}"));
            assert!((TIER_FUZZY..TIER_SUBSTR).contains(&s), "{q} {name} {s}");
        }
        assert!(fuzzy("Visual Studio Code", "vsc") > fuzzy("vast scratch cache folder", "vsc"));
        for (q, name) in [
            ("abc", "a_long_boring_config"),
            ("oge", "Google"),
            ("v", "Visual"),
            ("zz", "Visual Studio Code"),
            ("csv", "Visual Studio Code"),
        ] {
            assert_eq!(fuzzy(name, q), None, "{q} {name}");
        }
        // Bytes of one character must not be assembled from two: é is C3 A9, this has C3 A0 C2 A9.
        assert_eq!(fuzzy("à©", "é"), None);
        assert_eq!(fuzzy("aà©", "aé"), None);
        assert_eq!(fuzzy(&"a".repeat(200), &"a".repeat(65)), None);
    }

    #[test]
    fn several_terms() {
        let all = |name: &str, terms: &[&str]| {
            let needles: Vec<Needle> = terms.iter().map(|t| Needle::new(t)).collect();
            score_terms(fold(name).as_bytes(), name.as_bytes(), &needles)
        };
        let both = all("Visual Studio Code", &["code", "vis"]).unwrap();
        assert!((TIER_WORD..TIER_PREFIX).contains(&both), "{both}");
        assert_eq!(all("Visual Studio Code", &["code", "zzz"]), None);
        assert_eq!(all("anything", &[]), Some(0));
    }

    #[test]
    fn globs() {
        let m = |p: &str, n: &str| glob_match(p.as_bytes(), n.as_bytes());
        assert!(m("*.pdf", "a.b.pdf"));
        assert!(!m("*.pdf", "a.pdfx"));
        assert!(m("?.txt", "é.txt"));
        assert!(!m("??.txt", "é.txt"));
        assert!(m("a*b*c", "axxbyyc"));
        assert!(m("*", ""));
        assert!(!m("?", ""));
        assert!(!m("", "a"));
    }

    #[test]
    fn highlights() {
        let term = |text: &str, kind: TermKind| Term { text: text.into(), kind };
        let plain = |t: &str| term(t, TermKind::Plain);
        assert_eq!(highlight("concat cat", &[plain("cat")]), [(7, 10)]);
        assert_eq!(highlight("Visual Studio Code", &[plain("vsc")]), [(0, 1), (7, 8), (14, 15)]);
        assert_eq!(highlight("Visual Studio Code", &[term("vsc", TermKind::Phrase)]), []);
        assert_eq!(highlight("Отчёт.DOCX", &[plain("docx"), plain("отч")]), [(0, 6), (11, 15)]);
        assert_eq!(highlight("abcdef", &[plain("bcd"), plain("cde")]), [(1, 5)]);
        assert_eq!(highlight("aaxc.Log", &[term("*a?c.log", TermKind::Glob)]), [(1, 2), (3, 8)]);
        assert_eq!(highlight("abc", &[term("*.log", TermKind::Glob)]), []);
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self, bound: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % bound as u64) as usize
        }
        fn string(&mut self, alphabet: &[char], max: usize) -> String {
            let len = self.next(max + 1);
            (0..len).map(|_| alphabet[self.next(alphabet.len())]).collect()
        }
    }

    fn naive_glob(p: &[char], s: &[char]) -> bool {
        match p.split_first() {
            None => s.is_empty(),
            Some(('*', rest)) => (0..=s.len()).any(|i| naive_glob(rest, &s[i..])),
            Some((&c, rest)) => {
                s.split_first().is_some_and(|(&d, tail)| (c == '?' || c == d) && naive_glob(rest, tail))
            }
        }
    }

    #[test]
    fn properties() {
        let names = ['a', 'b', 'A', 'B', '1', ' ', '.', '_', '-', '(', 'é', 'É', '日'];
        let needles = ['a', 'b', '1', '.', ' ', 'é', '日'];
        let patterns = ['a', 'b', 'é', '日', '*', '?', '.'];
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for _ in 0..40_000 {
            let name = rng.string(&names, 20);
            let folded = fold(&name);
            let (f, o) = (folded.as_bytes(), name.as_bytes());
            let needle = Needle::new(&rng.string(&needles, 4));

            if let Some(pos) = memchr::memmem::find(f, &needle.text) {
                let s = score_substring(f, o, pos, &needle);
                let range = match pos {
                    0 => TIER_PREFIX..TIER_EXACT + 2_000,
                    _ => TIER_SUBSTR..TIER_PREFIX,
                };
                assert!(range.contains(&s), "{name:?} {s}");
            }
            if let Some(s) = score_fuzzy(f, o, &needle) {
                assert!((TIER_FUZZY..TIER_SUBSTR).contains(&s), "{name:?} {s}");
                assert_eq!(needle.mask & !char_mask(f), 0, "{name:?}");
                let mut rest = folded.chars();
                let subsequence = std::str::from_utf8(&needle.text).unwrap();
                assert!(subsequence.chars().all(|c| rest.any(|d| d == c)), "{name:?} {subsequence:?}");
            }

            let pattern = rng.string(&patterns, 6);
            let expected =
                naive_glob(&pattern.chars().collect::<Vec<_>>(), &folded.chars().collect::<Vec<_>>());
            assert_eq!(glob_match(pattern.as_bytes(), f), expected, "{pattern:?} {folded:?}");

            let terms = [
                Term { text: String::from_utf8(needle.text.clone()).unwrap(), kind: TermKind::Plain },
                Term { text: pattern, kind: TermKind::Glob },
            ];
            let mut end = 0;
            for (i, (a, b)) in highlight(&name, &terms).into_iter().enumerate() {
                assert!((i == 0 || a > end) && a < b && b <= name.len(), "{name:?}");
                assert!(name.is_char_boundary(a) && name.is_char_boundary(b), "{name:?}");
                end = b;
            }
        }
    }

    /// `cargo test --release -p search-core -- --ignored --nocapture`
    #[test]
    #[ignore = "micro benchmark: read the printed ns per call"]
    fn bench_scoring() {
        use std::hint::black_box;
        let names = [
            "Visual Studio Code",
            "my-repo",
            "repository",
            "a_long_boring_config_file_name.backup.json",
            "PowerShell",
            "IMG_20240131_235959.jpg",
            "Google Chrome",
            "node_modules",
        ]
        .map(|n| (fold(n), n));
        const ROUNDS: usize = 500_000;
        let run = |label: &str, hits: &[(&(String, &str), Needle)], f: &dyn Fn(&str, &str, &Needle)| {
            let start = std::time::Instant::now();
            for _ in 0..ROUNDS {
                for ((folded, orig), needle) in hits {
                    f(black_box(folded), black_box(orig), black_box(needle));
                }
            }
            let ns = start.elapsed().as_nanos() as f64 / (ROUNDS * hits.len()) as f64;
            println!("{label}: {ns:.1} ns/call over {} names", hits.len());
        };
        let pick = |query: &str| {
            let needle = Needle::new(query);
            names
                .iter()
                .filter(|(f, _)| needle.mask & !char_mask(f.as_bytes()) == 0)
                .map(|n| (n, needle.clone()))
                .collect::<Vec<_>>()
        };
        let substring: Vec<_> = ["o", "co", "repo", "name", "shell"]
            .iter()
            .flat_map(|q| pick(q))
            .filter(|((f, _), n)| memchr::memmem::find(f.as_bytes(), &n.text).is_some())
            .collect();
        run("score_substring", &substring, &|f, o, n| {
            let pos = memchr::memchr(n.text[0], f.as_bytes()).unwrap_or(0);
            let pos = if f.as_bytes()[pos..].starts_with(&n.text) {
                pos
            } else {
                f.find(std::str::from_utf8(&n.text).unwrap()).unwrap()
            };
            black_box(score_substring(f.as_bytes(), o.as_bytes(), pos, n));
        });
        let fuzzy: Vec<_> = ["vsc", "ps", "gchr", "abc", "img24"].iter().flat_map(|q| pick(q)).collect();
        run("score_fuzzy", &fuzzy, &|f, o, n| {
            black_box(score_fuzzy(f.as_bytes(), o.as_bytes(), n));
        });
    }
}
