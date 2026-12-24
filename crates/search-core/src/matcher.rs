//! Name matching and scoring. Owner: SF-03. Called in the engine's hot loop: no allocation.
//!
//! Tiers (docs/SEARCH.md): exact > prefix > word boundary > substring > fuzzy. The usage bonus is
//! bounded to less than one tier.

pub const TIER_EXACT: i32 = 10_000;
pub const TIER_PREFIX: i32 = 8_000;
pub const TIER_WORD: i32 = 6_000;
pub const TIER_SUBSTR: i32 = 4_000;
pub const TIER_FUZZY: i32 = 1_000;
/// Largest usage/favorite bonus; below the distance of two tiers.
pub const MAX_BONUS: i32 = 1_900;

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
                _ => 29,
            }
    })
}

/// Score of a contiguous match of `needle_len` bytes at `pos`. `orig` is the unfolded name (same
/// length as `folded`) and is only used to see camelCase boundaries. Best-boundary search over
/// later occurrences is the callee's job.
pub fn score_substring(_folded: &[u8], _orig: &[u8], _pos: usize, _needle: &Needle) -> i32 {
    0
}

/// Subsequence match for abbreviations (`vsc` -> `Visual Studio Code`). `None` when it does not match
/// or is too weak to be useful. Must be linear in the name length.
pub fn score_fuzzy(_folded: &[u8], _orig: &[u8], _needle: &Needle) -> Option<i32> {
    None
}

/// `*`/`?` wildcard match over the whole folded name; linear time with one backtrack point.
pub fn glob_match(_pattern: &[u8], _folded: &[u8]) -> bool {
    false
}

/// Byte ranges of `original` (display text) to highlight for the query's terms, sorted, not
/// overlapping, on character boundaries. Not a hot path.
pub fn highlight(_original: &str, _terms: &[crate::query::Term]) -> Vec<(usize, usize)> {
    Vec::new()
}
