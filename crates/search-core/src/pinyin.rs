//! Latin letters find Chinese names by their Pinyin: full syllables (`beijing` for 北京), first
//! letters (`bj`), both mixed (`beij`, `bjing`), with the last syllable possibly half typed. The
//! match is one contiguous run of the name; its other characters match as written. Called in the
//! engine's hot loop: no allocation. A name without a Han character costs one look at its bytes.
use crate::matcher::{is_boundary, len_bonus, TIER_EXACT, TIER_PREFIX, TIER_SUBSTR, TIER_WORD};

include!(concat!(env!("OUT_DIR"), "/pinyin_table.rs"));

/// Taken off a tier, so that a direct match of the same kind always wins, while a Pinyin match
/// still beats a direct one of the kind below.
const PENALTY: i32 = 1_000;
/// Longest needle in bytes: positions in it are the bits of a `u64`.
const MAX_NEEDLE: usize = 63;

/// May `folded` hold a Unified Ideograph (U+4E00..U+9FFF)? Only their UTF-8 lead bytes are checked.
#[inline]
pub fn has_han(folded: &[u8]) -> bool {
    folded.iter().any(|b| (0xE4..=0xE9).contains(b))
}

/// Can this needle match by Pinyin at all: it has a Latin letter and is not overly long.
#[inline]
pub fn applies(needle: &[u8]) -> bool {
    needle.len() <= MAX_NEEDLE && needle.iter().any(u8::is_ascii_lowercase)
}

/// Indices into [`SYLLABLES`]; `u16::MAX` marks the end.
fn readings(c: &[u8]) -> &'static [u16] {
    let &[a @ 0xE4..=0xE9, b, c] = c else { return &[] };
    let code = (usize::from(a & 0x0F) << 12) | (usize::from(b & 0x3F) << 6) | usize::from(c & 0x3F);
    let set = code.checked_sub(0x4E00).and_then(|i| CHARS.get(i));
    set.map_or(&[], |&s| &SETS[usize::from(s)])
}

/// The needle positions reachable after the name character `c`, coming from the positions `from`.
/// Bit `needle.len()` means the whole needle is used up.
#[inline]
fn step(c: &[u8], needle: &[u8], from: u64) -> u64 {
    let readings = readings(c);
    let (mut next, mut rest) = (0u64, from);
    while rest != 0 {
        let j = rest.trailing_zeros() as usize;
        rest &= rest - 1;
        let Some(tail) = needle.get(j..).filter(|t| !t.is_empty()) else { continue };
        if tail.starts_with(c) {
            next |= 1 << (j + c.len());
        }
        for syllable in readings.iter().filter_map(|&r| SYLLABLES.get(usize::from(r))) {
            let syllable = syllable.as_bytes();
            if syllable.starts_with(tail) {
                // The end of the needle: a first letter, a whole or a half typed syllable.
                next |= 1 << needle.len();
            } else if tail.starts_with(syllable) {
                next |= 1 << (j + syllable.len());
            }
            if tail[0] == syllable[0] {
                next |= 1 << (j + 1);
            }
        }
    }
    next
}

fn char_end(s: &[u8], at: usize) -> usize {
    let mut end = at + 1;
    while s.get(end).is_some_and(|&b| b & 0xC0 == 0x80) {
        end += 1;
    }
    end
}

/// Is the match ending at `end` the whole name, or all of it but the last extension?
fn is_stem(folded: &[u8], end: usize) -> bool {
    match folded.get(end..) {
        Some([]) => true,
        Some([b'.', ext @ ..]) => memchr::memchr(b'.', ext).is_none(),
        _ => false,
    }
}

/// Matches `needle` from the character at `start`: the end of the shortest match, or of the whole
/// stem when `start` is 0 and that matches too.
fn match_at(folded: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    let (mut states, mut at, mut found) = (1u64, start, None);
    while states != 0 && at < folded.len() {
        let end = char_end(folded, at);
        states = step(&folded[at..end.min(folded.len())], needle, states);
        at = end;
        if states & (1 << needle.len()) != 0 {
            found = found.or(Some(at));
            if start != 0 {
                break;
            }
            if is_stem(folded, at) {
                return Some(at);
            }
        }
    }
    found
}

/// The best Pinyin match as `(tier, start, end)`: at the start of the name, else at the start of a
/// word, else anywhere. `orig` is only used to see camelCase boundaries.
fn best(folded: &[u8], orig: &[u8], needle: &[u8]) -> Option<(i32, usize, usize)> {
    if !has_han(folded) || !applies(needle) {
        return None;
    }
    let (mut start, mut inside) = (0, None);
    while start < folded.len() {
        if let Some(end) = match_at(folded, needle, start) {
            if start == 0 {
                let tier = if is_stem(folded, end) { TIER_EXACT } else { TIER_PREFIX };
                return Some((tier, start, end));
            }
            if is_boundary(folded, orig, start) {
                return Some((TIER_WORD, start, end));
            }
            inside = inside.or(Some((TIER_SUBSTR, start, end)));
        }
        start = char_end(folded, start);
    }
    inside
}

/// Byte range of the characters that `needle` matches by Pinyin.
pub fn find(folded: &[u8], orig: &[u8], needle: &[u8]) -> Option<(usize, usize)> {
    best(folded, orig, needle).map(|(_, start, end)| (start, end))
}

/// Score of the Pinyin match, on the scale of [`crate::matcher`]. Ask for a direct match first.
pub fn score(folded: &[u8], orig: &[u8], needle: &[u8]) -> Option<i32> {
    best(folded, orig, needle).map(|(tier, ..)| tier - PENALTY + len_bonus(folded.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matcher::{highlight, score_terms, Needle};
    use crate::query::{Term, TermKind};
    use crate::text::fold;

    fn found<'a>(name: &'a str, query: &str) -> Option<&'a str> {
        let folded = fold(name);
        find(folded.as_bytes(), name.as_bytes(), query.as_bytes()).map(|(a, b)| &name[a..b])
    }

    fn scored(name: &str, query: &str) -> Option<i32> {
        score_terms(fold(name).as_bytes(), name.as_bytes(), &[Needle::new(query)])
    }

    #[test]
    fn syllables_initials_and_mixed() {
        for query in ["beijing", "bj", "beij", "bjing", "beiji", "bjin", "b", "bei"] {
            assert!(found("北京", query).is_some(), "{query}");
        }
        for query in ["j", "jing"] {
            assert_eq!(found("北京", query), Some("京"), "{query}");
        }
        assert_eq!(found("中国银行", "zgyh"), Some("中国银行"));
        assert_eq!(found("中国银行", "zhongguoyh"), Some("中国银行"));
        for query in ["a", "e", "i", "p", "x", "bk", "ejing", "beijingx", "bjj", "bei jing", "北x"] {
            assert_eq!(found("北京", query), None, "{query}");
        }
    }

    #[test]
    fn several_readings() {
        for query in ["yinhang", "yh", "yinxing"] {
            assert_eq!(found("银行", query), Some("银行"), "{query}");
        }
        for query in ["changda", "zhangda"] {
            assert!(found("长大", query).is_some(), "{query}");
        }
        assert!(found("重庆", "chongqing").is_some() && found("重要", "zhongyao").is_some());
        assert!(found("女", "nv").is_some());
        assert!(found("策略", "celue").is_some() && found("策略", "celve").is_some());
    }

    #[test]
    fn mixed_scripts_and_highlights() {
        assert_eq!(found("2024北京report.docx", "bjrep"), Some("北京rep"));
        assert_eq!(found("My 北京 Trip", "bj"), Some("北京"));
        assert_eq!(found("My 北京 Trip", "mybj"), None, "the space is part of the name");
        assert_eq!(found("abc北京", "cbj"), Some("c北京"));
        assert_eq!(found("北京", "北j"), Some("北京"));
        // The run at the start of a word is preferred to an earlier one inside a word.
        assert_eq!(found("东北京 北京", "bj"), Some("北京"));
        assert_eq!(found("东北京 北京", "dbj"), Some("东北京"));

        let marked =
            |name: &str, text: &str, kind: TermKind| highlight(name, &[Term { text: text.into(), kind }]);
        assert_eq!(marked("My 北京.txt", "bj", TermKind::Plain), [(3, 9)]);
        assert_eq!(marked("My 北京.txt", "jing", TermKind::Plain), [(6, 9)]);
        assert_eq!(marked("My 北京.txt", "bj", TermKind::Phrase), []);
        assert_eq!(marked("bj 北京", "bj", TermKind::Plain), [(0, 2)], "direct first");
    }

    #[test]
    fn no_match_without_han() {
        for name in ["beijing.txt", "Big Job", "отчёт bj", "日本の", "ひら"] {
            assert_eq!(found(name, "nihon"), None, "{name}");
        }
        for name in ["Big Job", "Ünïcode", "한글", "㐀"] {
            assert_eq!(found(name, "bj"), None, "{name}");
        }
        assert!(!applies(b"2024") && !applies("北".as_bytes()) && applies(b"a1"));
        // Bytes that are not valid UTF-8 (stored surrogates, damage) are harmless.
        assert_eq!(find(&[0xE5, 0x8C], &[0xE5, 0x8C], b"bj"), None);
        assert_eq!(find(&[0xE4], &[0xE4], b"bj"), None);
    }

    #[test]
    fn one_letter_needs_that_initial() {
        for (name, query) in [("上海", "b"), ("天气", "b"), ("上海", "n")] {
            assert_eq!(scored(name, query), None, "{name} {query}");
        }
        assert!(scored("上海", "s").is_some() && scored("上海", "h").is_some());
    }

    #[test]
    fn a_direct_match_wins_within_its_kind() {
        let order = |names: &[&str]| {
            let scores: Vec<i32> = names.iter().map(|n| scored(n, "bj").expect(n)).collect();
            assert!(scores.windows(2).all(|w| w[0] > w[1]), "{names:?} {scores:?}");
        };
        // Exact, prefix, word, substring: the direct one of each kind, then the Pinyin one.
        order(&["bj.txt", "北京.txt", "bj report", "北京报告", "my bj", "my 北京", "xxbjx", "东北京"]);
    }

    /// Also the size of the data in the program.
    #[test]
    fn table_is_small() {
        let text: usize = SYLLABLES.iter().map(|s| s.len()).sum();
        let bytes = size_of_val(&CHARS) + size_of_val(&SETS) + size_of_val(&SYLLABLES) + text;
        println!("{bytes} bytes, {} syllables, {} sets", SYLLABLES.len(), SETS.len());
        assert!(bytes < 100_000, "{bytes}");
    }
}
