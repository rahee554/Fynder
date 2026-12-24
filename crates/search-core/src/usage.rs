//! Per-user usage history: frequency with recency decay, plus favorites and query affinity.
//! Owner: SF-03. Pure data; `launcher-core` persists it (it is serde serializable).
use crate::types::StableId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageEntry {
    pub id: StableId,
    /// Last known path: shown in "recent" lists and used when the id can not be resolved.
    pub path: String,
    pub is_dir: bool,
    /// Decayed open count at `last_used`.
    pub weight: f32,
    /// Unix seconds.
    pub last_used: i64,
    pub favorite: bool,
    /// Folded queries that led here, most recent first, bounded.
    pub queries: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UsageStore {
    entries: Vec<UsageEntry>,
    /// When false nothing is recorded and `boosts`/`recent` are empty; favorites keep working.
    pub enabled: bool,
}

impl UsageStore {
    /// Bound on stored entries (favorites are never evicted).
    pub const MAX_ENTRIES: usize = 2_000;

    pub fn record_open(&mut self, _id: StableId, _path: &str, _is_dir: bool, _query: &str, _now: i64) {}
    pub fn set_favorite(&mut self, _id: StableId, _path: &str, _is_dir: bool, _favorite: bool) {}
    pub fn is_favorite(&self, _id: StableId) -> bool {
        false
    }
    /// Bonus per entry for the given folded query, each `0..=matcher::MAX_BONUS`.
    pub fn boosts(&self, _query: &str, _now: i64) -> Vec<(StableId, i32)> {
        Vec::new()
    }
    pub fn recent(&self, _limit: usize, _now: i64) -> Vec<&UsageEntry> {
        Vec::new()
    }
    pub fn favorites(&self) -> Vec<&UsageEntry> {
        Vec::new()
    }
    pub fn remove(&mut self, _id: StableId) {}
    /// Drops history but keeps favorites.
    pub fn clear_history(&mut self) {}
    pub fn entries(&self) -> &[UsageEntry] {
        &self.entries
    }
}
