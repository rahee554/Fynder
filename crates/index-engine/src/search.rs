//! Query execution over the live state of the selected volumes.
//!
//! One pass per query term scans the folded name blob with a SIMD substring search; every hit is
//! checked against the rest of the query and scored in place. Work is split into chunks of records
//! that a small thread pool shares. Nothing here allocates per record.
use crate::base::{unpack_size, unpack_time, View, HAN_BLOCK, NONE};
use crate::builder::EXT_NONE;
use crate::rules::{self, BIAS_SCALE};
use crate::state::State;
use memchr::memmem::Finder;
use rayon::prelude::*;
use search_core::matcher::{self, Needle, TIER_SUBSTR, TIER_WORD};
use search_core::{flags, kinds, pinyin, CancelToken, Query, RecordRef, StableId, TermKind};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

/// Records per unit of parallel work: about 1.5 MB of names.
const CHUNK: u32 = 64 * 1024;
/// Terms beyond this number are ignored (they are tracked in a 32-bit set).
const MAX_TERMS: usize = 24;
/// Taken off for every further term that only matches a parent folder.
const PARENT_MATCH_PENALTY: i32 = 300;
/// Added to a quarter of the score when a term only matches a parent folder.
const PARENT_MATCH_BASE: i32 = 1_200;
/// For what lies directly in the folder that is searched: it is in sight there, so it goes before
/// everything deeper down. More than the distance between any two match tiers.
pub const NEAR_BONUS: i32 = 7_000;
/// Minutes that one point of a place weighs in a list by date: junk folders fall back by months.
const PLACE_MINUTES: i32 = 144;
const DIR_BONUS: i32 = 60;
/// For similar names with the words in the order they were typed.
const ORDER_BONUS: i32 = 600;
/// Puts typing errors in a single word below the names it may abbreviate.
const SINGLE_TYPO_PENALTY: i32 = 3_000;
/// Fuzzy matching runs only when a query finds fewer exact-substring results than this.
const FUZZY_BELOW: usize = 24;
/// Longest parent chain that is followed.
const MAX_DEPTH: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    #[default]
    Relevance,
    Name,
    Folder,
    Size,
    Modified,
    Type,
}

#[derive(Clone, Debug)]
pub struct SearchOptions {
    /// Keep this many of the best results; `usize::MAX` for all.
    pub limit: usize,
    pub sort: SortKey,
    pub descending: bool,
    /// Usage bonus per item, see `UsageStore::boosts`.
    pub boosts: Vec<(StableId, i32)>,
    /// Restrict the search to these items (`recent:`, `fav:`).
    pub only: Option<Vec<StableId>>,
    pub fuzzy: bool,
    pub hidden: Hidden,
    /// When nothing matches, look among the hidden items that `hidden` left out.
    pub hidden_last: bool,
    /// Without a text: the newest first. For `Relevance` only.
    pub newest: bool,
    /// When nothing matches, look for similar names: one letter off, or only some of the words.
    pub loose: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            limit: 100,
            sort: SortKey::Relevance,
            descending: false,
            boosts: Vec::new(),
            only: None,
            fuzzy: true,
            hidden: Hidden::All,
            hidden_last: false,
            newest: false,
            loose: false,
        }
    }
}

/// What a search does with hidden items. A folder that the search is limited to counts as open: what
/// is in it is not hidden by the folder itself or those above.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hidden {
    All,
    /// Hidden folders by their name, but neither hidden files nor anything inside a hidden folder.
    Folders,
    /// Only hidden items and what is inside hidden folders.
    Only,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ranked {
    pub record: RecordRef,
    pub score: i32,
}

/// One volume taking part in a search, and the part of it that is in scope.
pub(crate) struct Target<'a> {
    pub slot: u16,
    pub state: &'a State,
    /// Original node numbers of the folders to search below; `[0]` for everything.
    pub dirs: Vec<u32>,
    /// The folder the user searches in (original node), see [`NEAR_BONUS`].
    pub near: Option<u32>,
}

#[derive(Default)]
pub(crate) struct Found {
    pub hits: Vec<Ranked>,
    pub total: usize,
    /// Nothing matched; these names are only similar.
    pub loose: bool,
    /// Only hidden items matched, see `SearchOptions::hidden_last`.
    pub hidden: bool,
    /// Hidden items with the words in their names, while `hits` are only abbreviations.
    pub aside: Vec<Ranked>,
}

enum Kind {
    Contiguous { fuzzy: bool },
    Glob(Vec<u8>),
    Path(Vec<Finder<'static>>),
}

struct CTerm {
    /// What to scan for: the text, or the longest literal piece of a pattern. May be empty.
    needle: Needle,
    finder: Finder<'static>,
    kind: Kind,
    /// May also match Chinese names by Pinyin.
    pinyin: bool,
}

impl CTerm {
    fn new(t: &search_core::Term) -> CTerm {
        let (text, kind) = match &t.kind {
            TermKind::Plain => (t.text.as_str(), Kind::Contiguous { fuzzy: true }),
            TermKind::Phrase => (t.text.as_str(), Kind::Contiguous { fuzzy: false }),
            TermKind::Glob => {
                let piece = t.text.split(['*', '?']).max_by_key(|p| p.len()).unwrap_or("");
                (piece, Kind::Glob(t.text.clone().into_bytes()))
            }
            TermKind::Path { dirs } => {
                let dirs = dirs.iter().map(|d| Finder::new(d.as_bytes()).into_owned()).collect();
                (t.text.as_str(), Kind::Path(dirs))
            }
        };
        let pinyin = matches!(kind, Kind::Contiguous { fuzzy: true }) && pinyin::applies(text.as_bytes());
        CTerm { needle: Needle::new(text), finder: Finder::new(text.as_bytes()).into_owned(), kind, pinyin }
    }

    /// Plain or quoted text, which may also match a parent folder.
    fn contiguous(&self) -> bool {
        matches!(self.kind, Kind::Contiguous { .. })
    }

    /// Position of the match in the name alone.
    #[inline]
    fn find(&self, folded: &[u8]) -> Option<usize> {
        match &self.kind {
            Kind::Glob(p) => matcher::glob_match(p, folded).then_some(0),
            _ if self.needle.text.is_empty() => Some(0),
            _ => self.finder.find(folded),
        }
    }

    /// Score of the Pinyin match in a name that does not contain the text itself. Out of line: the
    /// loops over Latin names must not pay for it.
    #[cold]
    #[inline(never)]
    fn by_pinyin(&self, folded: &[u8], orig: &[u8]) -> Option<i32> {
        pinyin::score(folded, orig, &self.needle.text)
    }

    fn score(&self, folded: &[u8], orig: &[u8], pos: usize) -> i32 {
        match self.kind {
            Kind::Glob(_) => TIER_SUBSTR,
            _ if self.needle.text.is_empty() => TIER_SUBSTR,
            _ => matcher::score_substring(folded, orig, pos, &self.needle),
        }
    }
}

struct Plan<'q> {
    query: &'q Query,
    terms: Vec<CTerm>,
    negatives: Vec<CTerm>,
    exts: Vec<Vec<u8>>,
    not_exts: Vec<Vec<u8>>,
    hidden: Hidden,
    /// Something matched but was left out as hidden.
    left_out: AtomicBool,
    newest: bool,
    /// Several plain or quoted terms, which may stand side by side in a name.
    run: bool,
    /// Union of the masks of all terms, for the fuzzy pass.
    mask: u32,
}

// Verdicts on an extension id.
const EXT_NO: u8 = 0;
const EXT_YES: u8 = 1;
const EXT_BY_NAME: u8 = 2;

struct Volume<'a> {
    target: &'a Target<'a>,
    st: &'a State,
    v: View<'a>,
    /// Verdict per extension id; empty when there is no extension filter.
    ext: Vec<u8>,
    /// `Base::han_blocks`; empty when no term can match by Pinyin or no name is Chinese.
    han: &'a [bool],
    ranges: Vec<Range<u32>>,
}

fn has_ext(folded: &[u8], exts: &[Vec<u8>]) -> bool {
    exts.iter().any(|e| {
        folded.len() > e.len() + 1 && folded.ends_with(e) && folded[folded.len() - e.len() - 1] == b'.'
    })
}

/// How a list of wanted extensions relates to a record's last extension.
fn ext_verdict(list: &[Vec<u8>], ext: &[u8]) -> u8 {
    let mut verdict = EXT_NO;
    for want in list {
        match memchr::memrchr(b'.', want) {
            None if want == ext => return EXT_YES,
            // A compound extension (`tar.gz`) needs a look at the name.
            Some(p) if &want[p + 1..] == ext => verdict = EXT_BY_NAME,
            _ => {}
        }
    }
    verdict
}

impl<'a> Volume<'a> {
    fn new(target: &'a Target<'a>, plan: &Plan) -> Volume<'a> {
        let st = target.state;
        let v = st.base.view();
        let mut ext = Vec::new();
        if !plan.exts.is_empty() || !plan.not_exts.is_empty() {
            let verdict = |i| {
                let text = v.ext_text(i);
                let want = if plan.exts.is_empty() { EXT_YES } else { ext_verdict(&plan.exts, text) };
                match (want, ext_verdict(&plan.not_exts, text)) {
                    (EXT_NO, _) | (_, EXT_YES) => EXT_NO,
                    (EXT_YES, EXT_NO) => EXT_YES,
                    _ => EXT_BY_NAME,
                }
            };
            ext = (0..v.ext_count()).map(verdict).collect();
        }
        let mut ranges = Vec::new();
        for &d in &target.dirs {
            ranges.extend(st.ranges_below(&v, d));
        }
        // Overlapping scopes (one folder inside another) must not give duplicates.
        ranges.sort_by_key(|r| r.start);
        let mut merged: Vec<Range<u32>> = Vec::with_capacity(ranges.len());
        for r in ranges {
            match merged.last_mut() {
                Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
                _ => merged.push(r),
            }
        }
        let mut han: &[bool] = &[];
        if plan.terms.iter().any(|t| t.pinyin) {
            han = st.base.han_blocks();
            if !han.contains(&true) {
                han = &[];
            }
        }
        Volume { target, st, v, ext, han, ranges: merged }
    }

    /// Is a Pinyin match worth a look? Changed records are few and always are.
    #[inline]
    fn may_have_han(&self, node: u32) -> bool {
        node >= self.st.n() || self.han.get((node / HAN_BLOCK) as usize) == Some(&true)
    }

    fn in_scope(&self, node: u32) -> bool {
        self.target.dirs.iter().any(|&d| self.st.is_below(&self.v, node, d))
    }

    fn record(&self, node: u32) -> RecordRef {
        RecordRef { generation: self.st.generation, slot: self.target.slot, index: node }
    }
}

/// Keeps the best `cap` results without a heap: collects up to twice as many, then cuts.
struct Best {
    cap: usize,
    floor: i32,
    items: Vec<Ranked>,
    total: usize,
    /// How many matched without an abbreviation. Set by [`everywhere`].
    literal: usize,
}

fn better(a: &Ranked, b: &Ranked) -> Ordering {
    let place = |r: &Ranked| (r.record.slot, r.record.index);
    b.score.cmp(&a.score).then_with(|| place(a).cmp(&place(b)))
}

impl Best {
    fn new(cap: usize) -> Best {
        Best { cap: cap.max(1), floor: i32::MIN, items: Vec::new(), total: 0, literal: 0 }
    }
    #[inline]
    fn push(&mut self, record: RecordRef, score: i32) {
        self.total += 1;
        if score < self.floor {
            return;
        }
        self.items.push(Ranked { record, score });
        if self.items.len() >= self.cap.saturating_mul(2) {
            self.cut();
        }
    }
    fn cut(&mut self) {
        if self.items.len() > self.cap {
            let (_, last, _) = self.items.select_nth_unstable_by(self.cap - 1, better);
            self.floor = last.score;
            self.items.truncate(self.cap);
        }
    }
    /// Like `merge`, for results that may have records in common: the better score counts.
    fn join(mut self, other: Best) -> Best {
        let mut at: HashMap<RecordRef, usize> =
            self.items.iter().enumerate().map(|(i, r)| (r.record, i)).collect();
        self.total += other.total;
        for r in other.items {
            match at.get(&r.record) {
                Some(&i) => {
                    self.items[i].score = self.items[i].score.max(r.score);
                    self.total -= 1;
                }
                None => {
                    at.insert(r.record, self.items.len());
                    self.items.push(r);
                }
            }
        }
        self.cut();
        self
    }
    fn merge(mut self, other: Best) -> Best {
        self.total += other.total;
        self.items.extend(other.items);
        self.cut();
        self
    }
}

/// Checks and scores single records. Owns the per-task cache of parent folder matches.
struct Eval<'a> {
    plan: &'a Plan<'a>,
    vol: &'a Volume<'a>,
    /// Direct-mapped: original folder number -> terms found in the names on its path, or `GONE`.
    parents: Vec<(u32, u32)>,
    /// Direct-mapped: original folder number -> is it, or a folder above it, hidden?
    buried: Vec<(u32, bool)>,
}

const GONE: u32 = u32::MAX;
const PARENT_CACHE: usize = 1024;

impl<'a> Eval<'a> {
    fn new(plan: &'a Plan<'a>, vol: &'a Volume<'a>) -> Self {
        Eval { plan, vol, parents: Vec::new(), buried: Vec::new() }
    }

    /// Everything except the terms: liveness, type, extension, size, date, exclusions.
    #[inline]
    fn passes(&self, node: u32, folded: &[u8]) -> bool {
        let (vol, f) = (self.vol, &self.plan.query.filters);
        let base = node < vol.st.n();
        if node == 0 || (base && vol.st.is_dead(node)) {
            return false;
        }
        let flags = if base && vol.st.patches.is_empty() {
            vol.v.flags[node as usize]
        } else {
            vol.st.meta(&vol.v, node).flags
        };
        let is_dir = flags & flags::DIR != 0;
        if f.dirs.is_some_and(|d| d != is_dir) {
            return false;
        }
        if !vol.ext.is_empty() {
            let verdict = if is_dir {
                u8::from(self.plan.exts.is_empty())
            } else if base {
                let id = vol.v.ext.get(node as usize).copied().unwrap_or(EXT_NONE);
                vol.ext.get(id as usize).copied().unwrap_or(EXT_BY_NAME)
            } else {
                EXT_BY_NAME
            };
            let by_name = || {
                (self.plan.exts.is_empty() || has_ext(folded, &self.plan.exts))
                    && !has_ext(folded, &self.plan.not_exts)
            };
            if verdict == EXT_NO || (verdict == EXT_BY_NAME && !by_name()) {
                return false;
            }
        }
        if f.size.is_some() || f.modified.is_some() {
            let m = vol.st.meta(&vol.v, node);
            let size = unpack_size(m.size).filter(|_| !is_dir);
            if f.size.is_some_and(|(lo, hi)| !size.is_some_and(|s| (lo..=hi).contains(&s))) {
                return false;
            }
            let time = unpack_time(m.modified);
            if f.modified.is_some_and(|(lo, hi)| !time.is_some_and(|t| (lo..=hi).contains(&t))) {
                return false;
            }
        }
        self.plan.negatives.iter().all(|n| n.find(folded).is_none())
    }

    /// Whether `Plan::hidden` lets a record through. For records that match otherwise: this looks at
    /// the folders above.
    fn visible(&mut self, node: u32) -> bool {
        if self.plan.hidden == Hidden::All {
            return true;
        }
        let vol = self.vol;
        let flags = vol.st.meta(&vol.v, node).flags;
        let own = flags & (flags::HIDDEN | flags::SYSTEM) != 0;
        let inside = self.is_buried(vol.st.parent(&vol.v, node), 0);
        if self.plan.hidden == Hidden::Only {
            return own || inside;
        }
        let folder = flags & flags::DIR != 0 && flags & flags::SYSTEM == 0;
        let shown = !inside && (!own || folder);
        if !shown {
            self.plan.left_out.store(true, AtomicOrdering::Relaxed);
        }
        shown
    }

    fn is_buried(&mut self, dir: u32, depth: usize) -> bool {
        if dir == 0 || self.vol.target.dirs.contains(&dir) || depth >= MAX_DEPTH {
            return false;
        }
        if self.buried.is_empty() {
            self.buried = vec![(NONE, false); PARENT_CACHE];
        }
        let at = dir as usize % PARENT_CACHE;
        if self.buried[at].0 == dir {
            return self.buried[at].1;
        }
        let vol = self.vol;
        let buried = vol.st.current(dir).is_some_and(|cur| {
            vol.st.meta(&vol.v, cur).flags & flags::HIDDEN != 0
                || self.is_buried(vol.st.parent(&vol.v, cur), depth + 1)
        });
        self.buried[at] = (dir, buried);
        buried
    }

    /// Ranking share of the place and kind of a record.
    fn place(&self, node: u32) -> i32 {
        let vol = self.vol;
        let flags = vol.st.meta(&vol.v, node).flags;
        let dir = if flags & flags::DIR != 0 { DIR_BONUS } else { 0 };
        let near = vol.target.near.is_some_and(|n| n == vol.st.parent(&vol.v, node));
        let near = if near { NEAR_BONUS } else { 0 };
        vol.st.bias(&vol.v, node) as i32 * BIAS_SCALE + dir + near - rules::flag_penalty(flags)
    }

    /// Terms contained in the names on the path from this folder up to the root.
    fn parent_terms(&mut self, dir: u32, depth: usize) -> u32 {
        if dir == 0 {
            return 0;
        }
        if self.parents.is_empty() {
            self.parents = vec![(NONE, 0); PARENT_CACHE];
        }
        let at = dir as usize % PARENT_CACHE;
        if self.parents[at].0 == dir {
            return self.parents[at].1;
        }
        let vol = self.vol;
        let bits = match vol.st.current(dir) {
            Some(cur) if depth < MAX_DEPTH => {
                match self.parent_terms(vol.st.parent(&vol.v, cur), depth + 1) {
                    GONE => GONE,
                    up => {
                        let folded = vol.st.folded(&vol.v, cur);
                        let terms = self.plan.terms.iter().enumerate();
                        let own = terms.filter(|(_, t)| {
                            t.contiguous()
                                && (t.finder.find(folded).is_some()
                                    || (t.pinyin
                                        && vol.may_have_han(cur)
                                        && t.by_pinyin(folded, folded).is_some()))
                        });
                        own.fold(up, |bits, (k, _)| bits | 1 << k)
                    }
                }
            }
            _ => GONE,
        };
        self.parents[at] = (dir, bits);
        bits
    }

    /// Do the folder parts of `work\client\x` appear in this order above `node`?
    fn dirs_match(&self, node: u32, dirs: &[Finder<'static>]) -> bool {
        let vol = self.vol;
        let mut wanted = dirs.iter().rev();
        let Some(mut want) = wanted.next() else { return true };
        let mut at = vol.st.parent(&vol.v, node);
        for _ in 0..MAX_DEPTH {
            if at == 0 {
                return false;
            }
            let Some(cur) = vol.st.current(at) else { return false };
            if want.find(vol.st.folded(&vol.v, cur)).is_some() {
                match wanted.next() {
                    Some(next) => want = next,
                    None => return true,
                }
            }
            at = vol.st.parent(&vol.v, cur);
        }
        false
    }

    /// Score of a record, or `None`. `driver` is the term whose scan led here when every term has its
    /// own scan: the record is skipped if an earlier term matches its name too, because that scan
    /// reports it.
    fn score(&mut self, node: u32, folded: &[u8], driver: Option<usize>) -> Option<i32> {
        if !self.passes(node, folded) {
            return None;
        }
        let (plan, vol) = (self.plan, self.vol);
        if plan.terms.is_empty() {
            if !self.visible(node) {
                return None;
            }
            if plan.newest {
                let changed = unpack_time(vol.st.meta(&vol.v, node).modified).unwrap_or(0);
                let minutes = (changed / 60).clamp(0, i64::from(i32::MAX / 2)) as i32;
                return Some(minutes + self.place(node) * PLACE_MINUTES);
            }
            return Some(TIER_SUBSTR + self.place(node));
        }
        let orig = vol.st.name(&vol.v, node);
        let (mut min, mut sum, mut named, mut missing) = (i32::MAX, 0, 0, 0u32);
        for (k, t) in plan.terms.iter().enumerate() {
            match t.find(folded) {
                Some(_) if driver.is_some_and(|d| k < d) => return None,
                Some(pos) => {
                    let s = t.score(folded, orig, pos);
                    min = min.min(s);
                    sum += s;
                    named += 1;
                }
                None => {
                    let by_pinyin = t.pinyin && vol.may_have_han(node);
                    match by_pinyin.then(|| t.by_pinyin(folded, orig)).flatten() {
                        Some(s) => {
                            min = min.min(s);
                            sum += s;
                            named += 1;
                        }
                        None if plan.terms.len() > 1 && t.contiguous() => missing |= 1 << k,
                        None => return None,
                    }
                }
            }
        }
        if named == 0 {
            return None;
        }
        if missing != 0 {
            let above = self.parent_terms(vol.st.parent(&vol.v, node), 0);
            if above == GONE || missing & !above != 0 {
                return None;
            }
        }
        for t in &plan.terms {
            if matches!(&t.kind, Kind::Path(dirs) if !self.dirs_match(node, dirs)) {
                return None;
            }
        }
        let mut score = min + (sum / named - min) / 16;
        if missing != 0 {
            // Below every name that has all the words, but still in the order of the tiers.
            score = score / 4 + PARENT_MATCH_BASE - (missing.count_ones() as i32 - 1) * PARENT_MATCH_PENALTY;
        } else if plan.run {
            let run = matcher::score_run(folded, orig, plan.terms.iter().map(|t| &t.needle));
            score = score.max(run.unwrap_or(0));
        }
        self.visible(node).then(|| score + self.place(node))
    }

    /// Like `score`, but plain terms may also match as abbreviations; `None` when no term needs that,
    /// or when `score` accepts the record (a term found in a parent folder), so that it is not
    /// reported twice.
    fn score_fuzzy(&mut self, node: u32, folded: &[u8]) -> Option<i32> {
        let vol = self.vol;
        let orig = vol.st.name(&vol.v, node);
        let (mut min, mut sum, mut used) = (i32::MAX, 0, false);
        for t in &self.plan.terms {
            let s = match t.find(folded) {
                Some(pos) => t.score(folded, orig, pos),
                None if matches!(t.kind, Kind::Contiguous { fuzzy: true }) => {
                    used = true;
                    matcher::score_fuzzy(folded, orig, &t.needle)?
                }
                None => return None,
            };
            min = min.min(s);
            sum += s;
        }
        if !used
            || !self.passes(node, folded)
            || self.score(node, folded, None).is_some()
            || !self.visible(node)
        {
            return None;
        }
        Some(min + (sum / self.plan.terms.len() as i32 - min) / 16 + self.place(node))
    }

    /// For a search that found nothing: terms may be one letter off. `all`: every term has to be
    /// there somehow, otherwise most of them are enough.
    fn score_loose(&mut self, node: u32, folded: &[u8], mask: u32, all: bool) -> Option<i32> {
        let (plan, vol) = (self.plan, self.vol);
        let orig = vol.st.name(&vol.v, node);
        // `solid`: words long enough to say something on their own.
        let (mut sum, mut found, mut solid, mut above) = (0, 0i32, 0, None);
        let (mut last, mut in_order) = (None, true);
        for t in &plan.terms {
            let contained = (t.needle.mask & !mask == 0).then(|| t.find(folded)).flatten();
            let own = match contained {
                Some(pos) => Some((pos, t.score(folded, orig, pos))),
                None if matches!(t.kind, Kind::Contiguous { fuzzy: true }) => {
                    matcher::score_typo(folded, orig, mask, &t.needle)
                }
                None => None,
            };
            match own {
                Some((pos, s)) => {
                    sum += s;
                    found += 1;
                    in_order &= last < Some(pos);
                    last = Some(pos);
                    solid += usize::from(t.needle.text.len() > 2);
                }
                None if all => {
                    let bits = *above.get_or_insert_with(|| {
                        // Only for names that have something themselves: most have nothing.
                        self.parent_terms(vol.st.parent(&vol.v, node), 0)
                    });
                    let k = plan.terms.iter().position(|x| std::ptr::eq(x, t))?;
                    if bits == GONE || bits & 1 << k == 0 {
                        return None;
                    }
                }
                None => {}
            }
        }
        if solid == 0
            || 2 * found < plan.terms.len() as i32
            || !self.passes(node, folded)
            || !self.visible(node)
        {
            return None;
        }
        let order = if in_order && found > 1 { ORDER_BONUS } else { 0 };
        Some(found * 3_000 + sum / (4 * found) + order + self.place(node))
    }

    /// Reports every matching record of `range` whose name contains the text of term `k`.
    /// `dedupe`: the other terms get a scan of their own, see `score`.
    fn scan_term(&mut self, k: usize, dedupe: bool, range: Range<u32>, best: &mut Best) {
        let plan = self.plan;
        match self.vol.st.base.name_map() {
            Some(map) => {
                map.parts(range, &plan.terms[k].needle.text, |r| self.scan_names(k, dedupe, r, best))
            }
            None => self.scan_names(k, dedupe, range, best),
        }
    }

    fn scan_names(&mut self, k: usize, dedupe: bool, range: Range<u32>, best: &mut Best) {
        let (v, plan) = (self.vol.v, self.plan);
        let (first, end) = (range.start as usize, range.end as usize);
        let (Some(&from), Some(&to)) = (v.name_off.get(first), v.name_off.get(end)) else { return };
        let Some(blob) = v.folded.get(from as usize..to as usize) else { return };
        let term = &plan.terms[k];
        let single = plan.terms.len() == 1 && term.contiguous();
        let one_byte = (term.needle.text.len() == 1).then(|| term.needle.text[0]);
        let (mut at, mut rec) = (0usize, first);
        while let Some(rest) = blob.get(at..) {
            let hit = match one_byte {
                Some(b) => memchr::memchr(b, rest),
                None => term.finder.find(rest),
            };
            let Some(p) = hit else { break };
            let pos = (from as usize + at + p) as u32;
            rec = record_at(v.name_off, rec, end, pos);
            let (folded, node) = (v.folded(rec), rec as u32);
            let score = if single {
                (self.passes(node, folded) && self.visible(node)).then(|| {
                    let inside = pos.saturating_sub(v.name_off[rec]) as usize;
                    matcher::score_substring(folded, v.name(rec), inside, &term.needle) + self.place(node)
                })
            } else {
                self.score(node, folded, dedupe.then_some(k))
            };
            if let Some(score) = score {
                best.push(self.vol.record(node), score);
            }
            // On to the next name; always forward, even if the offsets are damaged.
            let next = v.name_off.get(rec + 1).copied().unwrap_or(to).max(pos + 1);
            at = (next - from) as usize;
        }
    }

    /// Reports every record of `range` that passes; for queries without a text to scan for.
    fn scan_all(&mut self, range: Range<u32>, best: &mut Best) {
        let vol = self.vol;
        for node in range {
            // The extension column alone settles most records of an extension search.
            let ext = vol.v.ext.get(node as usize).and_then(|&id| vol.ext.get(id as usize));
            if ext == Some(&EXT_NO) && !self.plan.exts.is_empty() {
                continue;
            }
            if let Some(score) = self.score(node, vol.v.folded(node as usize), None) {
                best.push(vol.record(node), score);
            }
        }
    }

    /// Reports the Chinese names that only Pinyin finds: no scan for a term's text leads to them.
    fn scan_pinyin(&mut self, range: Range<u32>, best: &mut Best) {
        let vol = self.vol;
        let mut from = range.start;
        while from < range.end {
            let to = (from / HAN_BLOCK + 1).saturating_mul(HAN_BLOCK).min(range.end);
            let wanted = if vol.may_have_han(from) { from..to } else { from..from };
            from = to;
            let Some(masks) = vol.v.mask.get(wanted.start as usize..wanted.end as usize) else { return };
            for (node, &mask) in wanted.zip(masks) {
                if mask & matcher::MASK_NON_ASCII == 0 {
                    continue;
                }
                let folded = vol.v.folded(node as usize);
                if pinyin::has_han(folded) && self.plan.terms.iter().all(|t| t.finder.find(folded).is_none())
                {
                    if let Some(score) = self.score(node, folded, None) {
                        best.push(vol.record(node), score);
                    }
                }
            }
        }
    }

    fn scan_fuzzy(&mut self, range: Range<u32>, best: &mut Best) {
        let vol = self.vol;
        let Some(masks) = vol.v.mask.get(range.start as usize..range.end as usize) else { return };
        for (node, &mask) in range.zip(masks) {
            if self.plan.mask & !mask == 0 {
                if let Some(score) = self.score_fuzzy(node, vol.v.folded(node as usize)) {
                    best.push(vol.record(node), score);
                }
            }
        }
    }
}

impl Eval<'_> {
    fn scan_loose(&mut self, all: bool, range: Range<u32>, best: &mut Best) {
        let vol = self.vol;
        let Some(masks) = vol.v.mask.get(range.start as usize..range.end as usize) else { return };
        for (node, &mask) in range.zip(masks) {
            if let Some(score) = self.score_loose(node, vol.v.folded(node as usize), mask, all) {
                best.push(vol.record(node), score);
            }
        }
    }
}

/// The record whose name contains blob offset `pos`, searching forward from `lo` in `[lo, hi)`.
#[inline]
fn record_at(off: &[u32], mut lo: usize, hi: usize, pos: u32) -> usize {
    let mut step = 1;
    while lo + step < hi && off[lo + step] <= pos {
        lo += step;
        step *= 2;
    }
    let end = (lo + step).min(hi).max(lo + 1);
    lo + off[lo + 1..end].partition_point(|&o| o <= pos)
}

#[derive(Clone, Copy)]
enum Pass {
    /// Scan for the text of this term.
    Term(usize),
    All,
    Pinyin,
    Fuzzy,
    Loose {
        all: bool,
    },
}

/// Runs the query. Volumes that are not in `targets` are not touched at all.
pub(crate) fn run(targets: &[Target], query: &Query, opts: &SearchOptions, cancel: &CancelToken) -> Found {
    let mut exts: Vec<Vec<u8>> = query.filters.exts.iter().map(|e| e.clone().into_bytes()).collect();
    if query.filters.app {
        exts.extend(kinds::APP.iter().map(|e| e.as_bytes().to_vec()));
    }
    let terms: Vec<CTerm> = query.terms.iter().take(MAX_TERMS).map(CTerm::new).collect();
    let mut plan = Plan {
        query,
        run: terms.len() > 1 && terms.iter().all(|t| t.contiguous() && !t.needle.text.is_empty()),
        newest: opts.newest && opts.sort == SortKey::Relevance,
        mask: terms.iter().fold(0, |m, t| m | t.needle.mask),
        negatives: query.negatives.iter().take(MAX_TERMS).map(CTerm::new).collect(),
        terms,
        exts,
        not_exts: query.filters.not_exts.iter().map(|e| e.clone().into_bytes()).collect(),
        hidden: match opts.only {
            _ if query.filters.hidden => Hidden::Only,
            // What the user opened or marked himself is shown wherever it is.
            Some(_) => Hidden::All,
            None => opts.hidden,
        },
        left_out: AtomicBool::new(false),
    };
    let volumes: Vec<Volume> = targets.iter().map(|t| Volume::new(t, &plan)).collect();
    let cap = if opts.sort == SortKey::Relevance { opts.limit } else { usize::MAX };

    let (mut loose, mut hidden, mut aside) = (false, false, Vec::new());
    let best = match &opts.only {
        Some(ids) => listed(&plan, &volumes, ids, opts, cap),
        None => {
            let mut best = everywhere(&plan, &volumes, opts, cap, cancel);
            if opts.hidden_last
                && plan.hidden == Hidden::Folders
                && best.literal == 0
                && plan.left_out.load(AtomicOrdering::Relaxed)
                && !cancel.is_cancelled()
            {
                plan.hidden = Hidden::Only;
                if best.items.is_empty() {
                    best = everywhere(&plan, &volumes, opts, cap, cancel);
                    hidden = !best.items.is_empty();
                } else {
                    // Some name can nearly always be read as an abbreviation. That does not keep a
                    // hidden file with this very name from being found.
                    let literal = SearchOptions { fuzzy: false, ..opts.clone() };
                    aside = everywhere(&plan, &volumes, &literal, cap, cancel).items;
                }
                plan.hidden = Hidden::Folders;
            }
            // A quoted phrase is meant literally.
            let may = opts.loose
                && opts.sort == SortKey::Relevance
                && plan.terms.iter().any(|t| matches!(t.kind, Kind::Contiguous { fuzzy: true }))
                && plan.terms.iter().all(CTerm::contiguous);
            // In a large index some name can nearly always be read as an abbreviation of the words, or
            // has one in the middle of another word (`usersUtils`) and the rest in a folder above. Such
            // hits alone do not keep a typing error from being found.
            let several = plan.terms.len() > 1;
            let weak = several
                && best.total < FUZZY_BELOW
                && best.items.iter().all(|r| r.score < TIER_WORD / 4 + PARENT_MATCH_BASE);
            if may && (best.literal == 0 || weak) && !hidden && aside.is_empty() && !cancel.is_cancelled() {
                let mut similar = scan(&plan, &volumes, &[Pass::Loose { all: true }], false, cap, cancel);
                let abbreviated = !best.items.is_empty();
                if abbreviated && !several {
                    // One word: `qrep` is rather short for something than a wrong `prep`.
                    similar.items.iter_mut().for_each(|r| r.score -= SINGLE_TYPO_PENALTY);
                }
                // The search with typing errors finds the real matches again; those are not similar names.
                let known: HashSet<RecordRef> = best.items.iter().map(|r| r.record).collect();
                loose = similar.items.iter().any(|r| !known.contains(&r.record)) && (several || !abbreviated);
                best = best.join(similar);
            }
            if may && several && best.items.is_empty() && !cancel.is_cancelled() {
                best = scan(&plan, &volumes, &[Pass::Loose { all: false }], false, cap, cancel);
                loose = !best.items.is_empty();
            }
            best
        }
    };
    if cancel.is_cancelled() {
        return Found::default();
    }
    let Best { items: mut hits, total, .. } = best;
    sort(&volumes, &mut hits, opts);
    hits.truncate(opts.limit);
    sort(&volumes, &mut aside, opts);
    aside.truncate(opts.limit);
    Found { hits, total, loose, hidden, aside }
}

fn everywhere(
    plan: &Plan,
    volumes: &[Volume],
    opts: &SearchOptions,
    cap: usize,
    cancel: &CancelToken,
) -> Best {
    let all_contiguous = plan.terms.iter().all(CTerm::contiguous);
    let has_text = |t: &CTerm| !t.needle.text.is_empty();
    // A pattern or path must match the name, so its own scan finds everything. Plain terms may also
    // match a parent, so each needs a scan.
    let mut passes: Vec<Pass> = if plan.terms.is_empty() {
        vec![Pass::All]
    } else if all_contiguous && plan.terms.iter().all(has_text) {
        (0..plan.terms.len()).map(Pass::Term).collect()
    } else {
        let driver = plan.terms.iter().position(|t| !t.contiguous() && has_text(t));
        vec![driver.map_or(Pass::All, Pass::Term)]
    };
    // A scan of everything, or for a pattern that the name must hold, sees these names anyway.
    let by_text = all_contiguous && matches!(passes.first(), Some(Pass::Term(_)));
    if by_text && plan.terms.iter().any(|t| t.pinyin) {
        passes.push(Pass::Pinyin);
    }
    let mut best = scan(plan, volumes, &passes, all_contiguous, cap, cancel);
    let literal = best.total;

    let too_few = best.total < FUZZY_BELOW.min(opts.limit);
    let worth_it = |t: &CTerm| matches!(t.kind, Kind::Contiguous { fuzzy: true }) && t.needle.text.len() > 1;
    let fuzzy = opts.fuzzy && too_few && all_contiguous && plan.terms.iter().any(worth_it);
    if fuzzy && !cancel.is_cancelled() {
        best = best.merge(scan(plan, volumes, &[Pass::Fuzzy], false, cap, cancel));
    }
    best = boost(plan, volumes, opts, best, fuzzy);
    best.literal = literal;
    best
}

fn scan(
    plan: &Plan,
    volumes: &[Volume],
    passes: &[Pass],
    dedupe: bool,
    cap: usize,
    cancel: &CancelToken,
) -> Best {
    let mut jobs: Vec<(&Volume, Pass, Range<u32>)> = Vec::new();
    for vol in volumes {
        for &pass in passes {
            if matches!(pass, Pass::Pinyin) && vol.han.is_empty() {
                continue;
            }
            for r in &vol.ranges {
                let mut from = r.start;
                while from < r.end {
                    let to = from.saturating_add(CHUNK).min(r.end);
                    jobs.push((vol, pass, from..to));
                    from = to;
                }
            }
        }
    }
    let run = |mut best: Best, (vol, pass, range): &(&Volume, Pass, Range<u32>)| {
        if !cancel.is_cancelled() {
            let mut eval = Eval::new(plan, vol);
            match *pass {
                Pass::Term(k) => eval.scan_term(k, dedupe, range.clone(), &mut best),
                Pass::All => eval.scan_all(range.clone(), &mut best),
                Pass::Pinyin => eval.scan_pinyin(range.clone(), &mut best),
                Pass::Fuzzy => eval.scan_fuzzy(range.clone(), &mut best),
                Pass::Loose { all } => eval.scan_loose(all, range.clone(), &mut best),
            }
        }
        best
    };
    let mut best = if jobs.len() <= 1 {
        jobs.iter().fold(Best::new(cap), run)
    } else {
        let split = jobs.par_iter().with_max_len(1);
        split.fold(|| Best::new(cap), run).reduce(|| Best::new(cap), Best::merge)
    };
    // Changed records one by one: there are few.
    for vol in volumes {
        let mut eval = Eval::new(plan, vol);
        let whole = vol.target.dirs == [0];
        for (s, slot) in vol.st.slots.iter().enumerate().filter(|(_, s)| s.alive) {
            let node = vol.st.n() + s as u32;
            let score = match passes {
                [Pass::Fuzzy] if plan.mask & !slot.mask != 0 => None,
                [Pass::Fuzzy] => eval.score_fuzzy(node, slot.folded()),
                [Pass::Loose { all }] => eval.score_loose(node, slot.folded(), slot.mask, *all),
                _ => eval.score(node, slot.folded(), None),
            };
            if let Some(score) = score.filter(|_| whole || vol.in_scope(node)) {
                best.push(vol.record(node), score);
            }
        }
    }
    best
}

/// Current node for a stable id, if it is in scope.
fn known<'v>(volumes: &'v [Volume<'v>], id: StableId) -> Option<(&'v Volume<'v>, u32)> {
    let vol = volumes.iter().find(|v| v.st.info.key == id.volume)?;
    let node = vol.st.node_by_id(&vol.v, id.file)?;
    (node != 0 && vol.in_scope(node)).then_some((vol, node))
}

/// Score of a known item, and whether it took an abbreviation to match.
fn score_known(plan: &Plan, vol: &Volume, node: u32, fuzzy: bool) -> Option<(i32, bool)> {
    let mut eval = Eval::new(plan, vol);
    let folded = vol.st.folded(&vol.v, node);
    if let Some(score) = eval.score(node, folded, None) {
        return Some((score, false));
    }
    let possible = fuzzy && !plan.terms.is_empty() && plan.mask & !matcher::char_mask(folded) == 0;
    possible.then(|| eval.score_fuzzy(node, folded)).flatten().map(|s| (s, true))
}

/// Only the given items take part (`recent:`, `fav:`).
fn listed(plan: &Plan, volumes: &[Volume], ids: &[StableId], opts: &SearchOptions, cap: usize) -> Best {
    let bonus: HashMap<StableId, i32> = opts.boosts.iter().copied().collect();
    let mut best = Best::new(cap);
    for &id in ids.iter().collect::<HashSet<_>>() {
        let Some((vol, node)) = known(volumes, id) else { continue };
        if let Some((score, _)) = score_known(plan, vol, node, opts.fuzzy) {
            best.push(vol.record(node), score + bonus.get(&id).copied().unwrap_or(0));
        }
    }
    best
}

/// Adds the usage bonus. The few known items are scored on their own instead of looking up every hit
/// in the history; they may also match as abbreviations when nothing else is searched that way.
fn boost(plan: &Plan, volumes: &[Volume], opts: &SearchOptions, mut best: Best, fuzzy_ran: bool) -> Best {
    if opts.sort != SortKey::Relevance || plan.terms.is_empty() || opts.boosts.is_empty() {
        return best;
    }
    let mut extra: HashMap<RecordRef, i32> = HashMap::new();
    for &(id, bonus) in &opts.boosts {
        let Some((vol, node)) = known(volumes, id) else { continue };
        if let Some((score, abbreviated)) = score_known(plan, vol, node, opts.fuzzy) {
            let new = extra.insert(vol.record(node), score + bonus).is_none();
            // Nobody has counted it yet if the fuzzy pass did not run.
            best.total += usize::from(new && abbreviated && !fuzzy_ran);
        }
    }
    best.items.retain(|r| !extra.contains_key(&r.record));
    best.items.extend(extra.into_iter().map(|(record, score)| Ranked { record, score }));
    best
}

fn sort(volumes: &[Volume], hits: &mut [Ranked], opts: &SearchOptions) {
    let find = |r: &Ranked| volumes.iter().find(|v| v.target.slot == r.record.slot);
    let name = |r: &Ranked| find(r).map_or(&[][..], |v| v.st.folded(&v.v, r.record.index));
    let is_dir =
        |r: &Ranked| find(r).is_some_and(|v| v.st.meta(&v.v, r.record.index).flags & flags::DIR != 0);
    let by_name = |a: &Ranked, b: &Ranked| name(a).cmp(name(b)).then_with(|| better(a, b));
    let flip = |o: Ordering| if opts.descending { o.reverse() } else { o };
    match opts.sort {
        SortKey::Relevance => hits.par_sort_unstable_by(better),
        SortKey::Name => hits.par_sort_unstable_by(|a, b| flip(by_name(a, b))),
        SortKey::Size | SortKey::Modified => {
            let key = |r: &Ranked| {
                let m = find(r).map(|v| v.st.meta(&v.v, r.record.index))?;
                match opts.sort {
                    SortKey::Size => unpack_size(m.size).filter(|_| m.flags & flags::DIR == 0),
                    _ => unpack_time(m.modified).map(|t| t as u64),
                }
            };
            hits.par_sort_unstable_by(|a, b| {
                // Unknown values go last in both directions.
                let order = match (key(a), key(b)) {
                    (Some(x), Some(y)) => flip(x.cmp(&y)),
                    (x, y) => y.is_some().cmp(&x.is_some()),
                };
                order.then_with(|| by_name(a, b))
            });
        }
        SortKey::Type => {
            let ext = |r: &Ranked| {
                let dir = is_dir(r);
                (!dir, if dir { &[][..] } else { rules::ext_of(name(r)) })
            };
            hits.par_sort_unstable_by(|a, b| flip(ext(a).cmp(&ext(b))).then_with(|| by_name(a, b)));
        }
        SortKey::Folder => {
            // Far fewer folders than files: order the folders once, then compare numbers.
            let parent =
                |r: &Ranked| (r.record.slot, find(r).map_or(0, |v| v.st.parent(&v.v, r.record.index)));
            let dirs: HashSet<(u16, u32)> = hits.iter().map(parent).collect();
            let mut paths: Vec<(Vec<u8>, (u16, u32))> = Vec::with_capacity(dirs.len());
            for (slot, dir) in dirs {
                let mut text = Vec::new();
                if let Some(v) = volumes.iter().find(|v| v.target.slot == slot) {
                    text.extend(v.st.info.root.to_lowercase().bytes());
                    if let Some((path, _)) = v.st.current(dir).and_then(|c| v.st.rel_path(&v.v, c)) {
                        search_core::text::fold_wtf8(&path, &mut text);
                    }
                }
                paths.push((text, (slot, dir)));
            }
            paths.sort_unstable();
            let rank: HashMap<_, usize> = paths.into_iter().enumerate().map(|(i, p)| (p.1, i)).collect();
            hits.sort_by_cached_key(|r| {
                let k = rank.get(&parent(r)).copied().unwrap_or(0);
                (if opts.descending { usize::MAX - k } else { k }, name(r).to_vec())
            });
        }
    }
}
