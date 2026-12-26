//! Per-user usage history: frequency with recency decay, plus favorites and query affinity.
//! Owner: SF-03. Pure data; `launcher-core` persists it (it is serde serializable).
use crate::matcher::MAX_BONUS;
use crate::text::fold;
use crate::types::StableId;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// An open counts half as much after this long.
const HALF_LIFE_SECS: f64 = 14.0 * 86_400.0;
/// Decayed weight below which history no longer influences ranking (one open, about 60 days ago).
const NEGLIGIBLE: f32 = 0.05;
/// Weight at which the frequency part of the bonus saturates.
const FULL_WEIGHT: f32 = 50.0;
const MAX_WEIGHT: f32 = 1.0e6;
/// A folder that was looked at, or a file opened in another program, counts less than a result that
/// was picked here.
const VISIT_WEIGHT: f32 = 0.3;
/// Largest part of the bonus that a visited folder hands down to what is directly inside it.
const NEARBY_BONUS: f32 = 300.0;
const MAX_QUERIES: usize = 8;
const MAX_QUERY_BYTES: usize = 256;
pub const MAX_TAG_CHARS: usize = 32;
/// Tags of one item.
const MAX_TAGS: usize = 16;
/// Longest Windows path, 32 767 UTF-16 units, in UTF-8.
const MAX_PATH_BYTES: usize = 3 * 32_767;

// Bonus parts; their sum is `MAX_BONUS`. A pick for the same search outweighs frequency alone.
const FREQUENCY_BONUS: f32 = 500.0;
const SAME_QUERY_BONUS: f32 = 1_700.0;
const RELATED_QUERY_BONUS: f32 = 900.0;
const FAVORITE_BONUS: i32 = 400;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageEntry {
    pub id: StableId,
    /// Last known path: shown in "recent" lists and used when the id can not be resolved.
    pub path: String,
    #[serde(default)]
    pub is_dir: bool,
    /// Decayed open count at `last_used`.
    #[serde(default)]
    pub weight: f32,
    /// Unix seconds.
    #[serde(default)]
    pub last_used: i64,
    #[serde(default)]
    pub favorite: bool,
    /// Place among the favorites, from 1. 0: from a version without an order; those come first.
    #[serde(default)]
    pub order: u32,
    /// Folded queries that led here, most recent first, bounded.
    #[serde(default)]
    pub queries: Vec<String>,
    /// Tags of the user, see [`tag_name`]. Kept like a favorite.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// A tag as it is stored: trimmed, without the characters that end one. `None`: nothing is left, or it
/// is too long.
pub fn tag_name(text: &str) -> Option<String> {
    let clean: String = text.chars().filter(|c| !c.is_control() && !matches!(c, '"' | ',' | ';')).collect();
    let clean = clean.trim();
    (!clean.is_empty() && clean.chars().count() <= MAX_TAG_CHARS).then(|| clean.to_string())
}

fn same_tag(a: &str, b: &str) -> bool {
    fold(a) == fold(b)
}

impl UsageEntry {
    fn new(id: StableId, path: &str, is_dir: bool) -> Self {
        let path = path.to_owned();
        UsageEntry {
            id,
            path,
            is_dir,
            weight: 0.0,
            last_used: 0,
            favorite: false,
            order: 0,
            queries: Vec::new(),
            tags: Vec::new(),
        }
    }

    /// Never dropped by itself: the user put it there.
    fn is_kept(&self) -> bool {
        self.favorite || !self.tags.is_empty()
    }

    fn add_tags<'a>(&mut self, tags: impl Iterator<Item = &'a str>) {
        for tag in tags.filter_map(tag_name) {
            if self.tags.len() < MAX_TAGS && !self.tags.iter().any(|t| same_tag(t, &tag)) {
                self.tags.push(tag);
            }
        }
    }

    fn weight_at(&self, now: i64) -> f32 {
        let age = now.saturating_sub(self.last_used).max(0) as f64;
        self.weight * 0.5f64.powf(age / HALF_LIFE_SECS) as f32
    }

    fn bonus(&self, query: &str, now: i64) -> i32 {
        let favorite = if self.favorite { FAVORITE_BONUS } else { 0 };
        let weight = self.weight_at(now);
        if weight < NEGLIGIBLE {
            return favorite;
        }
        let frequency = (weight.ln_1p() / FULL_WEIGHT.ln_1p()).min(1.0) * FREQUENCY_BONUS;
        let affinity = if query.is_empty() {
            0.0
        } else if self.queries.iter().any(|q| q == query) {
            SAME_QUERY_BONUS
        } else if self.queries.iter().any(|q| q.starts_with(query) || query.starts_with(q.as_str())) {
            RELATED_QUERY_BONUS
        } else {
            0.0
        };
        // Old picks fade, but keep at least half their pull until they become negligible.
        let affinity = affinity * (0.5 + 0.5 * weight.min(1.0));
        ((frequency + affinity) as i32 + favorite).clamp(0, MAX_BONUS)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(from = "Stored")]
pub struct UsageStore {
    entries: Vec<UsageEntry>,
    /// When false nothing is recorded and `boosts`/`recent` are empty; favorites keep working.
    pub enabled: bool,
}

/// What is read from disk, before [`UsageStore::sanitize`].
#[derive(Deserialize)]
#[serde(default)]
struct Stored {
    entries: Vec<UsageEntry>,
    enabled: bool,
}

impl Default for Stored {
    fn default() -> Self {
        Stored { entries: Vec::new(), enabled: true }
    }
}

impl From<Stored> for UsageStore {
    fn from(stored: Stored) -> Self {
        let mut store = UsageStore { entries: stored.entries, enabled: stored.enabled };
        store.sanitize();
        store
    }
}

impl Default for UsageStore {
    fn default() -> Self {
        UsageStore { entries: Vec::new(), enabled: true }
    }
}

impl UsageStore {
    /// Bound on stored entries (favorites are never evicted).
    pub const MAX_ENTRIES: usize = 2_000;

    /// An empty store with history on.
    pub fn new() -> Self {
        Self::default()
    }

    /// Restores the invariants on data of unknown origin. Deserialising already calls it.
    pub fn sanitize(&mut self) {
        let mut seen = HashSet::new();
        self.entries.retain(|e| e.path.len() <= MAX_PATH_BYTES && seen.insert(e.id));
        for e in &mut self.entries {
            e.weight = if e.weight.is_finite() { e.weight.clamp(0.0, MAX_WEIGHT) } else { 0.0 };
            e.last_used = e.last_used.max(0);
            e.queries.retain(|q| !q.is_empty() && q.len() <= MAX_QUERY_BYTES);
            e.queries.truncate(MAX_QUERIES);
            let tags = std::mem::take(&mut e.tags);
            e.add_tags(tags.iter().map(String::as_str));
        }
        if self.entries.len() > Self::MAX_ENTRIES {
            let now = self.latest();
            self.entries.sort_by(|a, b| {
                b.is_kept().cmp(&a.is_kept()).then(b.weight_at(now).total_cmp(&a.weight_at(now)))
            });
            let kept = self.entries.iter().filter(|e| e.is_kept()).count();
            self.entries.truncate(kept.max(Self::MAX_ENTRIES));
        }
    }

    fn latest(&self) -> i64 {
        self.entries.iter().map(|e| e.last_used).max().unwrap_or(0)
    }

    fn position(&self, id: StableId) -> Option<usize> {
        self.entries.iter().position(|e| e.id == id)
    }

    /// Index of the entry for `id` with its path brought up to date, creating it (and evicting the
    /// lightest non-favorite when full). `None` when the store is full of favorites.
    fn upsert(&mut self, id: StableId, path: &str, is_dir: bool, now: i64) -> Option<usize> {
        if path.len() > MAX_PATH_BYTES {
            return None;
        }
        if let Some(i) = self.position(id) {
            let e = &mut self.entries[i];
            if e.path != path {
                path.clone_into(&mut e.path);
            }
            e.is_dir = is_dir;
            return Some(i);
        }
        if self.entries.len() >= Self::MAX_ENTRIES {
            let (i, _) = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| !e.is_kept())
                .min_by(|a, b| a.1.weight_at(now).total_cmp(&b.1.weight_at(now)))?;
            self.entries.swap_remove(i);
        }
        self.entries.push(UsageEntry::new(id, path, is_dir));
        Some(self.entries.len() - 1)
    }

    pub fn record_open(&mut self, id: StableId, path: &str, is_dir: bool, query: &str, now: i64) {
        if !self.enabled {
            return;
        }
        let Some(i) = self.upsert(id, path, is_dir, now) else { return };
        let e = &mut self.entries[i];
        e.weight = (e.weight_at(now) + 1.0).min(MAX_WEIGHT);
        e.last_used = now;
        let query = fold(query.trim());
        if !query.is_empty() && query.len() <= MAX_QUERY_BYTES {
            e.queries.retain(|q| *q != query);
            e.queries.insert(0, query);
            e.queries.truncate(MAX_QUERIES);
        }
    }

    /// A folder shown in Explorer or a file opened in another program at `at`. Older news than what
    /// is already known changes nothing.
    pub fn record_visit(&mut self, id: StableId, path: &str, is_dir: bool, at: i64) {
        if !self.enabled || self.position(id).is_some_and(|i| self.entries[i].last_used >= at) {
            return;
        }
        let Some(i) = self.upsert(id, path, is_dir, at) else { return };
        let e = &mut self.entries[i];
        e.weight = (e.weight_at(at) + VISIT_WEIGHT).min(MAX_WEIGHT);
        e.last_used = at;
    }

    /// Folded paths of the folders in use, each with a bonus for the items directly inside.
    pub fn nearby(&self, now: i64) -> HashMap<String, i32> {
        if !self.enabled {
            return HashMap::new();
        }
        let bonus = |weight: f32| (weight.ln_1p() / FULL_WEIGHT.ln_1p()).min(1.0) * NEARBY_BONUS;
        self.entries
            .iter()
            .filter(|e| e.is_dir)
            .map(|e| (e, e.weight_at(now)))
            .filter(|(_, weight)| *weight >= NEGLIGIBLE)
            .map(|(e, weight)| (fold(e.path.trim_end_matches('\\')), bonus(weight) as i32))
            .collect()
    }

    /// Like `upsert`, but also when only entries of the user are left.
    fn always(&mut self, id: StableId, path: &str, is_dir: bool) -> Option<usize> {
        let now = self.latest();
        self.upsert(id, path, is_dir, now).or_else(|| {
            (path.len() <= MAX_PATH_BYTES).then(|| {
                self.entries.push(UsageEntry::new(id, path, is_dir));
                self.entries.len() - 1
            })
        })
    }

    /// Takes the tags `remove` from an item and gives it the tags `add`.
    pub fn change_tags(&mut self, id: StableId, path: &str, is_dir: bool, add: &[String], remove: &[String]) {
        if add.is_empty() && self.position(id).is_none() {
            return;
        }
        let Some(i) = self.always(id, path, is_dir) else { return };
        let e = &mut self.entries[i];
        e.tags.retain(|t| !remove.iter().any(|r| same_tag(t, r)));
        e.add_tags(add.iter().map(String::as_str));
        // Nothing else is known about it.
        if !e.is_kept() && e.weight == 0.0 {
            self.entries.swap_remove(i);
        }
    }

    pub fn tags_of(&self, id: StableId) -> &[String] {
        self.position(id).map_or(&[], |i| &self.entries[i].tags)
    }

    /// Every tag with the number of items that have it, by name.
    pub fn tags(&self) -> Vec<(String, usize)> {
        let mut out: std::collections::BTreeMap<String, (String, usize)> = Default::default();
        for tag in self.entries.iter().flat_map(|e| &e.tags) {
            out.entry(fold(tag)).or_insert_with(|| (tag.clone(), 0)).1 += 1;
        }
        out.into_values().collect()
    }

    /// The entries that have all of `wanted` (folded). A name that no tag has stands for the tags that
    /// begin with it, so that results show while it is typed. Nothing wanted: everything with a tag.
    pub fn tagged(&self, wanted: &[String]) -> Vec<&UsageEntry> {
        let known: HashSet<String> = self.entries.iter().flat_map(|e| &e.tags).map(|t| fold(t)).collect();
        let fits = |e: &UsageEntry, want: &String| {
            e.tags.iter().map(|t| fold(t)).any(|t| {
                if known.contains(want) {
                    t == *want
                } else {
                    t.starts_with(want.as_str())
                }
            })
        };
        self.entries.iter().filter(|e| !e.tags.is_empty() && wanted.iter().all(|w| fits(e, w))).collect()
    }

    pub fn set_favorite(&mut self, id: StableId, path: &str, is_dir: bool, favorite: bool) {
        if favorite {
            let i = self.always(id, path, is_dir);
            if let Some(i) = i.filter(|&i| !self.entries[i].favorite) {
                let mut order = self.favorite_order();
                order.push(i);
                self.entries[i].favorite = true;
                self.number_favorites(&order);
            }
        } else if let Some(i) = self.position(id) {
            self.entries[i].favorite = false;
            self.entries[i].order = 0;
            // Nothing else was known about it.
            if self.entries[i].weight == 0.0 && self.entries[i].tags.is_empty() {
                self.entries.swap_remove(i);
            }
        }
    }

    /// Positions of the favorites in `entries`, in the order of the user.
    fn favorite_order(&self) -> Vec<usize> {
        let mut out: Vec<usize> = (0..self.entries.len()).filter(|&i| self.entries[i].favorite).collect();
        out.sort_by(|&a, &b| {
            let (a, b) = (&self.entries[a], &self.entries[b]);
            a.order.cmp(&b.order).then_with(|| a.path.cmp(&b.path))
        });
        out
    }

    fn number_favorites(&mut self, order: &[usize]) {
        for (n, &i) in (1..).zip(order) {
            self.entries[i].order = n;
        }
    }

    /// The item is now at `path`, or was made again there with a new id.
    pub fn found_again(&mut self, id: StableId, now: StableId, path: &str) {
        if path.len() > MAX_PATH_BYTES {
            return;
        }
        let Some(i) = self.position(id) else { return };
        if let Some(k) = self.position(now).filter(|&k| k != i) {
            // Known under both ids: one entry is enough.
            let (favorite, order) = (self.entries[i].favorite, self.entries[i].order);
            let tags = std::mem::take(&mut self.entries[i].tags);
            let other = &mut self.entries[k];
            if favorite && !other.favorite {
                (other.favorite, other.order) = (true, order);
            }
            other.add_tags(tags.iter().map(String::as_str));
            path.clone_into(&mut other.path);
            self.entries.swap_remove(i);
            return;
        }
        self.entries[i].id = now;
        path.clone_into(&mut self.entries[i].path);
    }

    /// Moves a favorite to the place of another one; those in between make room.
    pub fn move_favorite(&mut self, id: StableId, to: StableId) {
        let mut order = self.favorite_order();
        let find = |id| order.iter().position(|&i| self.entries[i].id == id);
        let (Some(from), Some(to)) = (find(id), find(to)) else { return };
        let moved = order.remove(from);
        order.insert(to, moved);
        self.number_favorites(&order);
    }

    pub fn is_favorite(&self, id: StableId) -> bool {
        self.entries.iter().any(|e| e.id == id && e.favorite)
    }

    /// Bonus per entry for the given folded query, each `0..=matcher::MAX_BONUS`.
    pub fn boosts(&self, query: &str, now: i64) -> Vec<(StableId, i32)> {
        if !self.enabled {
            return Vec::new();
        }
        let query = query.trim();
        self.entries.iter().map(|e| (e.id, e.bonus(query, now))).filter(|&(_, b)| b > 0).collect()
    }

    /// Opened entries, latest first.
    pub fn recent(&self, limit: usize, _now: i64) -> Vec<&UsageEntry> {
        if !self.enabled {
            return Vec::new();
        }
        let mut out: Vec<&UsageEntry> = self.entries.iter().filter(|e| e.weight > 0.0).collect();
        out.sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| a.path.cmp(&b.path)));
        out.truncate(limit);
        out
    }

    /// In the order of the user: new ones come last.
    pub fn favorites(&self) -> Vec<&UsageEntry> {
        self.favorite_order().into_iter().map(|i| &self.entries[i]).collect()
    }

    pub fn remove(&mut self, id: StableId) {
        self.entries.retain(|e| e.id != id);
    }

    /// Drops history but keeps favorites and tags.
    pub fn clear_history(&mut self) {
        self.entries.retain(UsageEntry::is_kept);
        for e in &mut self.entries {
            e.weight = 0.0;
            e.last_used = 0;
            e.queries.clear();
        }
    }

    pub fn entries(&self) -> &[UsageEntry] {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;

    fn id(file: u64) -> StableId {
        StableId { volume: 1, file }
    }

    fn open(s: &mut UsageStore, file: u64, query: &str, now: i64) {
        s.record_open(id(file), &format!("C:\\{file}"), false, query, now);
    }

    fn boost(s: &UsageStore, file: u64, query: &str, now: i64) -> i32 {
        s.boosts(query, now).iter().find(|b| b.0 == id(file)).map_or(0, |b| b.1)
    }

    #[test]
    fn tags_are_kept_found_and_taken_away() {
        let mut s = UsageStore::new();
        let list = |t: &[&str]| t.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let files = |s: &UsageStore, t: &[&str]| {
            let mut found: Vec<u64> = s.tagged(&list(t)).iter().map(|e| e.id.file).collect();
            found.sort_unstable();
            found
        };
        s.change_tags(id(1), "C:\\1", false, &list(&["Work", " work ", "Client A", "a,\"b"]), &[]);
        s.change_tags(id(2), "C:\\2", true, &list(&["work"]), &[]);
        s.change_tags(id(3), "C:\\3", true, &list(&["workshop", "", " , "]), &[]);
        assert_eq!(s.tags_of(id(1)), ["Work", "Client A", "ab"]);
        assert_eq!(
            s.tags(),
            [("ab".into(), 1), ("Client A".into(), 1), ("Work".into(), 2), ("workshop".into(), 1)]
        );
        assert_eq!(files(&s, &["work"]), [1, 2], "a whole tag does not stand for longer ones");
        assert_eq!(files(&s, &["wor"]), [1, 2, 3], "the beginning of one does");
        assert_eq!((files(&s, &["work", "client a"]), files(&s, &["none"])), (vec![1], vec![]));
        assert_eq!(files(&s, &[]), [1, 2, 3]);
        // Tags outlive the history, and a file that was saved anew keeps them.
        open(&mut s, 1, "x", NOW);
        s.clear_history();
        s.found_again(id(2), id(1), "C:\\1");
        assert_eq!(s.tags_of(id(1)).len(), 3);
        s.change_tags(id(1), "C:\\1", false, &[], &list(&["WORK", "client a", "ab"]));
        s.change_tags(id(9), "C:\\9", false, &[], &list(&["work"]));
        assert_eq!(s.entries().len(), 1, "an item without tags and history is forgotten");
    }

    #[test]
    fn frequency_recency_and_bounds() {
        let mut s = UsageStore::new();
        for _ in 0..1_000 {
            open(&mut s, 1, "a", NOW);
        }
        open(&mut s, 2, "", NOW);
        open(&mut s, 3, "", NOW - 14 * DAY);
        s.set_favorite(id(1), "C:\\1", false, true);
        assert_eq!(boost(&s, 1, "a", NOW), MAX_BONUS);
        assert!(boost(&s, 2, "", NOW) > boost(&s, 3, "", NOW));
        assert!((s.entries()[2].weight_at(NOW) - 0.5).abs() < 1e-3);
        // A year later only the favorite part is left.
        assert_eq!(s.boosts("a", NOW + 365 * DAY), [(id(1), FAVORITE_BONUS)]);
        // Clock going backwards neither panics nor inflates.
        assert!(boost(&s, 2, "", NOW - 100 * DAY) <= MAX_BONUS);
    }

    #[test]
    fn visits_count_less_and_reach_the_contents() {
        let mut s = UsageStore::new();
        s.record_visit(id(1), "E:\\Work", true, NOW);
        open(&mut s, 2, "", NOW);
        assert!(boost(&s, 1, "", NOW) > 0 && boost(&s, 1, "", NOW) < boost(&s, 2, "", NOW));
        assert_eq!(s.recent(9, NOW).len(), 2);
        // The same news twice, or older news, is no second visit.
        let before = s.entries()[0].clone();
        s.record_visit(id(1), "E:\\Work", true, NOW);
        s.record_visit(id(1), "E:\\Work", true, NOW - DAY);
        assert_eq!(s.entries()[0], before);
        for i in 1..200 {
            s.record_visit(id(1), "E:\\Work", true, NOW + i);
        }
        let near = s.nearby(NOW + 200);
        assert_eq!(near.len(), 1, "files hand nothing down");
        assert!((200..=300).contains(&near["e:\\work"]), "{near:?}");
        assert!(s.nearby(NOW + 400 * DAY).is_empty());
        s.enabled = false;
        s.record_visit(id(3), "E:\\Private", true, NOW + 300);
        assert!(s.nearby(NOW).is_empty() && s.entries().len() == 2);
    }

    #[test]
    fn same_search_comes_first() {
        let mut s = UsageStore::new();
        for _ in 0..100 {
            open(&mut s, 1, "other", NOW);
        }
        open(&mut s, 2, " Repo ", NOW - 14 * DAY);
        assert!(boost(&s, 2, "repo", NOW) > boost(&s, 1, "repo", NOW));
        assert!(boost(&s, 2, "rep", NOW) > boost(&s, 2, "zzz", NOW));
        assert!(boost(&s, 2, "repository", NOW) > boost(&s, 2, "zzz", NOW));
        assert!(boost(&s, 2, "repo", NOW) > boost(&s, 2, "rep", NOW));
    }

    #[test]
    fn queries_path_recent_favorites() {
        let mut s = UsageStore::new();
        for i in 0..20 {
            open(&mut s, 1, &format!("q{i}"), NOW);
        }
        open(&mut s, 1, "q15", NOW);
        assert_eq!(s.entries()[0].queries.len(), MAX_QUERIES);
        assert_eq!(s.entries()[0].queries[..2], ["q15", "q19"]);
        s.record_open(id(1), "D:\\renamed", false, "", NOW + 1);
        assert_eq!(s.entries()[0].path, "D:\\renamed");

        open(&mut s, 2, "", NOW + 5);
        s.set_favorite(id(9), "C:\\z", true, true);
        s.set_favorite(id(8), "C:\\b", true, true);
        assert_eq!(s.recent(10, NOW).iter().map(|e| e.id).collect::<Vec<_>>(), [id(2), id(1)]);
        assert_eq!(s.recent(1, NOW).len(), 1);
        assert_eq!(s.favorites().iter().map(|e| e.id).collect::<Vec<_>>(), [id(9), id(8)]);

        s.set_favorite(id(9), "C:\\z", true, false);
        assert!(!s.is_favorite(id(9)) && s.entries().iter().all(|e| e.id != id(9)));
        s.clear_history();
        assert_eq!(s.entries().len(), 1);
        assert!(s.is_favorite(id(8)) && s.recent(10, NOW).is_empty());
        s.remove(id(8));
        assert!(s.entries().is_empty());
    }

    #[test]
    fn favorites_keep_the_order_of_the_user() {
        let mut s = UsageStore::new();
        let order = |s: &UsageStore| s.favorites().iter().map(|e| e.id.file).collect::<Vec<_>>();
        // From a version without an order: by path, and new ones behind them.
        for (file, path) in [(1, "C:\\b"), (2, "C:\\a")] {
            let mut e = UsageEntry::new(id(file), path, true);
            e.favorite = true;
            s.entries.push(e);
        }
        assert_eq!(order(&s), [2, 1]);
        s.set_favorite(id(3), "A:\\", true, true);
        s.set_favorite(id(4), "B:\\", true, true);
        s.set_favorite(id(2), "C:\\a", true, true);
        assert_eq!(order(&s), [2, 1, 3, 4], "adding again moves nothing");
        s.move_favorite(id(4), id(1));
        assert_eq!(order(&s), [2, 4, 1, 3]);
        s.move_favorite(id(2), id(3));
        assert_eq!(order(&s), [4, 1, 3, 2]);
        s.move_favorite(id(2), id(77));
        s.move_favorite(id(4), id(4));
        assert_eq!(order(&s), [4, 1, 3, 2]);
        // Opening one, history and the removal of another do not change it.
        open(&mut s, 3, "", NOW);
        open(&mut s, 50, "", NOW);
        s.clear_history();
        s.set_favorite(id(1), "", true, false);
        assert_eq!(order(&s), [4, 3, 2]);
    }

    #[test]
    fn favorites_follow_their_folder() {
        let mut s = UsageStore::new();
        s.set_favorite(id(1), "E:\\a", true, true);
        s.set_favorite(id(2), "E:\\b", true, true);
        let list =
            |s: &UsageStore| s.favorites().iter().map(|e| (e.id.file, e.path.clone())).collect::<Vec<_>>();
        s.found_again(id(1), id(1), "F:\\renamed");
        assert_eq!(list(&s), [(1, "F:\\renamed".into()), (2, "E:\\b".into())]);
        // Deleted and made again.
        s.found_again(id(2), id(7), "E:\\b");
        assert_eq!(list(&s)[1], (7, "E:\\b".into()));
        // The new one was already opened: the favorite moves over and keeps its place.
        open(&mut s, 9, "", NOW);
        s.found_again(id(1), id(9), "F:\\renamed");
        assert_eq!(list(&s), [(9, "F:\\renamed".into()), (7, "E:\\b".into())]);
        assert_eq!(s.entries().len(), 2);
        s.found_again(id(50), id(51), "x");
        assert_eq!(s.entries().len(), 2);
    }

    #[test]
    fn disabled_records_nothing() {
        let mut s = UsageStore::new();
        assert!(s.enabled && UsageStore::default().enabled);
        open(&mut s, 1, "a", NOW);
        s.enabled = false;
        open(&mut s, 2, "a", NOW);
        assert_eq!(s.entries().len(), 1);
        assert!(s.boosts("a", NOW).is_empty() && s.recent(5, NOW).is_empty());
        s.set_favorite(id(3), "C:\\3", false, true);
        assert_eq!(s.favorites().len(), 1);
    }

    #[test]
    fn eviction_spares_favorites() {
        let mut s = UsageStore::new();
        s.set_favorite(id(0), "C:\\0", false, true);
        open(&mut s, 1, "", NOW - 30 * DAY);
        for i in 2..=UsageStore::MAX_ENTRIES as u64 {
            open(&mut s, i, "", NOW);
        }
        assert_eq!(s.entries().len(), UsageStore::MAX_ENTRIES);
        assert!(s.is_favorite(id(0)));
        assert!(s.entries().iter().all(|e| e.id != id(1)));
    }

    #[test]
    fn sanitize_bounds_untrusted_data() {
        let mut s = UsageStore::new();
        for (i, weight) in [f32::NAN, f32::INFINITY, -1.0].into_iter().enumerate() {
            let mut e = UsageEntry::new(id(i as u64), "C:\\x", false);
            e.weight = weight;
            e.last_used = i64::MIN;
            e.queries = vec!["q".repeat(MAX_QUERY_BYTES + 1); 3];
            e.queries.extend((0..20).map(|n| n.to_string()));
            s.entries.push(e);
        }
        s.entries.push(UsageEntry::new(id(0), "duplicate", false));
        s.entries.push(UsageEntry::new(id(7), &"x".repeat(MAX_PATH_BYTES + 1), false));
        for i in 100..100 + 2 * UsageStore::MAX_ENTRIES as u64 {
            s.entries.push(UsageEntry::new(id(i), "C:\\y", false));
        }
        s.entries.last_mut().unwrap().favorite = true;
        s.sanitize();
        assert_eq!(s.entries().len(), UsageStore::MAX_ENTRIES);
        assert_eq!(s.favorites().len(), 1);
        assert!(s.entries().iter().all(|e| e.weight == 0.0 && e.last_used >= 0));
        assert!(s.entries().iter().all(|e| e.queries.len() <= MAX_QUERIES && e.path.len() < 9));
        assert_eq!(s.entries().iter().filter(|e| e.id == id(0)).count(), 1);
    }
}
