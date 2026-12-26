//! Usage history and bounded launcher query history, stored in one file. Owner: SF-12.
//!
//! Privacy: when history is off nothing is recorded, existing history is cleared and personalization
//! stops. Favorites are kept (see `search_core::usage`). Saves are debounced by the caller.
//! Queries are recorded only when the user submits them, never per keystroke.

use crate::persist::{self, LoadNote, Raw};
use search_core::text::fold;
use search_core::usage::UsageStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;
use std::path::Path;

pub const CURRENT_VERSION: u32 = 1;
/// Largest history file read by `load_history`.
pub const MAX_FILE_BYTES: u64 = 16 << 20;
/// Most recent submitted queries kept.
pub const MAX_QUERIES: usize = 50;
pub const MAX_QUERY_CHARS: usize = 256;

/// Recently submitted queries, most recent first, folded and unique.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueryHistory {
    queries: Vec<String>,
}

impl QueryHistory {
    /// Records a submitted query. Does nothing when `enabled` is false, or when the text is blank,
    /// too long or contains control characters.
    pub fn record(&mut self, query: &str, enabled: bool) {
        if !enabled {
            return;
        }
        let trimmed = query.trim();
        if trimmed.is_empty()
            || trimmed.chars().count() > MAX_QUERY_CHARS
            || trimmed.chars().any(char::is_control)
        {
            return;
        }
        let folded = fold(trimmed);
        self.queries.retain(|q| *q != folded);
        self.queries.insert(0, folded);
        self.queries.truncate(MAX_QUERIES);
    }

    /// The `limit` most recent queries.
    pub fn recent(&self, limit: usize) -> &[String] {
        &self.queries[..limit.min(self.queries.len())]
    }

    pub fn clear(&mut self) {
        self.queries.clear();
    }

    fn sanitize(&mut self) {
        let mut cleaned: Vec<String> = Vec::with_capacity(self.queries.len().min(MAX_QUERIES));
        for q in self.queries.drain(..) {
            let t = q.trim();
            if t.is_empty() || t.chars().count() > MAX_QUERY_CHARS || t.chars().any(char::is_control) {
                continue;
            }
            let folded = fold(t);
            if !cleaned.contains(&folded) {
                cleaned.push(folded);
            }
            if cleaned.len() == MAX_QUERIES {
                break;
            }
        }
        self.queries = cleaned;
    }
}

/// Everything the launcher remembers about the user, in one file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub version: u32,
    pub usage: UsageStore,
    pub queries: QueryHistory,
    /// Unix seconds up to which the files that Windows lists as recently used were looked at.
    pub seen_until: i64,
    /// Folders that items were copied or moved to, the latest first.
    pub destinations: Vec<String>,
    /// History was dropped that files may still hold: save soon. [`save_history`] then also deletes
    /// the files set aside as `history.corrupt-<n>.json`. Not stored.
    #[serde(skip)]
    pub purge: bool,
    /// The file is there but could not be read. [`save_history`] then refuses to replace it. Not stored.
    #[serde(skip)]
    pub unread: bool,
}

pub const MAX_DESTINATIONS: usize = 6;

impl History {
    /// Remembers a folder that items were copied or moved to, unless history is off.
    pub fn record_destination(&mut self, folder: &str) {
        if self.usage.enabled {
            self.destinations.retain(|d| fold(d) != fold(folder));
            self.destinations.insert(0, folder.to_string());
            self.destinations.truncate(MAX_DESTINATIONS);
        }
    }
}

/// Applies the privacy switch. When off, usage stops recording and all history is cleared;
/// favorites and tags stay. Call this whenever the setting changes.
pub fn apply_privacy(history: &mut History, enabled: bool) {
    history.usage.enabled = enabled;
    if !enabled {
        clear_history(history);
    }
}

/// The "clear history" action: drops usage history, queries and destinations, keeps favorites and tags. Sets
/// [`History::purge`], so the next save removes them from the disk too.
pub fn clear_history(history: &mut History) {
    history.usage.clear_history();
    history.queries.clear();
    history.destinations.clear();
    history.purge = true;
}

/// Reads the history file. Unusable files are moved aside as `history.corrupt-<n>.json`. The
/// privacy switch is applied to the result, so a file written while history was on never records
/// again while the switch is off. In that case [`History::purge`] is set when there is something on
/// the disk to rewrite or delete; nothing is deleted here, as the caller may have fallen back to
/// "off" because the settings could not be read.
pub fn load_history(path: &Path, history_enabled: bool) -> (History, LoadNote) {
    let (mut history, note) = match persist::read_object(path, MAX_FILE_BYTES) {
        Raw::Missing => (History::default(), LoadNote::Missing),
        Raw::Unreadable(reason) => (History::default(), LoadNote::Unreadable { reason }),
        Raw::Invalid(reason) => (History::default(), persist::corrupt(path, reason)),
        Raw::Value(map) => {
            let from_version = map
                .get("version")
                .and_then(Value::as_u64)
                .map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX));
            match serde_json::from_value::<History>(Value::Object(map)) {
                Ok(history) => {
                    (history, LoadNote::Loaded { from_version, migrated: from_version < CURRENT_VERSION })
                }
                Err(e) => (
                    History::default(),
                    persist::corrupt(path, format!("history does not match the schema: {e}")),
                ),
            }
        }
    };
    history.unread = matches!(note, LoadNote::Unreadable { .. });
    history.version = CURRENT_VERSION;
    history.queries.sanitize();
    history.destinations.truncate(MAX_DESTINATIONS);
    apply_privacy(&mut history, history_enabled);
    history.purge = !history_enabled
        && (matches!(note, LoadNote::Loaded { .. })
            || persist::quarantined(path).is_ok_and(|files| !files.is_empty()));
    (history, note)
}

/// Writes the history atomically. The caller decides when (debounce) and applies privacy first. With
/// [`History::purge`] set it is an error if an old file could not be deleted; the new one is written.
pub fn save_history(path: &Path, history: &History) -> io::Result<()> {
    if history.unread {
        return Err(io::Error::other("the file could not be read, so it is not replaced"));
    }
    let mut copy = history.clone();
    copy.version = CURRENT_VERSION;
    copy.queries.sanitize();
    persist::save_json(path, &copy)?;
    if history.purge {
        for old in persist::quarantined(path)?.into_iter().chain(persist::abandoned(path)?) {
            std::fs::remove_file(old)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::testutil::TempDir;
    use std::fs;

    #[cfg(windows)]
    #[test]
    fn a_locked_history_is_never_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new("locked-history");
        let path = dir.file("history.json");
        let stored = br#"{"version":1,"queries":{"queries":["kept"]}}"#;
        fs::write(&path, stored).unwrap();
        let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        for enabled in [true, false] {
            let (mut history, note) = load_history(&path, enabled);
            assert!(matches!(note, LoadNote::Unreadable { .. }) && history.unread);
            clear_history(&mut history);
            assert!(save_history(&path, &history).is_err());
        }
        drop(lock);
        assert_eq!(fs::read(&path).unwrap(), stored);
        assert!(!load_history(&path, true).0.unread);
    }

    #[test]
    fn query_history_is_off_when_history_is_off() {
        let mut q = QueryHistory::default();
        q.record("rust", false);
        assert!(q.recent(10).is_empty());
        q.record("rust", true);
        assert_eq!(q.recent(10), ["rust"]);
    }

    #[test]
    fn query_history_dedupes_folds_and_orders() {
        let mut q = QueryHistory::default();
        q.record("Alpha", true);
        q.record("beta", true);
        q.record("  ALPHA  ", true);
        assert_eq!(q.recent(10), ["alpha", "beta"]);
        assert_eq!(q.recent(1), ["alpha"]);
        assert_eq!(q.recent(99).len(), 2);
    }

    #[test]
    fn query_history_is_bounded_and_rejects_hostile_text() {
        let mut q = QueryHistory::default();
        for i in 0..(MAX_QUERIES + 30) {
            q.record(&format!("query {i}"), true);
        }
        assert_eq!(q.recent(1000).len(), MAX_QUERIES);
        assert_eq!(q.recent(1)[0], format!("query {}", MAX_QUERIES + 29));
        q.record("   ", true);
        q.record(&"x".repeat(MAX_QUERY_CHARS + 1), true);
        q.record("line\nbreak", true);
        assert_eq!(q.recent(1)[0], format!("query {}", MAX_QUERIES + 29));
    }

    #[test]
    fn missing_file_gives_empty_history_with_privacy_applied() {
        let dir = TempDir::new("history-missing");
        let (h, note) = load_history(&dir.file("history.json"), true);
        assert_eq!(note, LoadNote::Missing);
        assert!(h.usage.enabled);
        let (h, _) = load_history(&dir.file("history.json"), false);
        assert!(!h.usage.enabled);
    }

    #[test]
    fn privacy_off_clears_queries_on_load_and_on_apply() {
        let dir = TempDir::new("history-privacy");
        let path = dir.file("history.json");
        fs::write(
            &path,
            br#"{"version":1,"usage":{"entries":[],"enabled":true},"queries":{"queries":["rust","go"]}}"#,
        )
        .unwrap();
        let (h, note) = load_history(&path, false);
        assert_eq!(note, LoadNote::Loaded { from_version: 1, migrated: false });
        assert!(h.queries.recent(10).is_empty());
        assert!(!h.usage.enabled);

        let (mut h, _) = load_history(&path, true);
        assert_eq!(h.queries.recent(10).len(), 2);
        apply_privacy(&mut h, false);
        assert!(h.queries.recent(10).is_empty());
    }

    #[test]
    fn save_then_load_round_trips_queries() {
        let dir = TempDir::new("history-roundtrip");
        let path = dir.file("history.json");
        let mut h = History::default();
        apply_privacy(&mut h, true);
        h.queries.record("calc", true);
        h.queries.record("notes", true);
        save_history(&path, &h).unwrap();
        let (loaded, note) = load_history(&path, true);
        assert_eq!(note, LoadNote::Loaded { from_version: 1, migrated: false });
        assert_eq!(loaded.queries.recent(10), ["notes", "calc"]);
        let files: Vec<String> = fs::read_dir(dir.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, vec!["history.json".to_string()]);
    }

    #[test]
    fn the_order_of_favorites_survives_a_restart() {
        let dir = TempDir::new("history-favorites");
        let path = dir.file("history.json");
        // As 0.1.0 wrote it, without an order.
        fs::write(
            &path,
            br#"{"version":1,"usage":{"enabled":true,"entries":[
                {"id":{"volume":1,"file":1},"path":"C:\\b","is_dir":true,"favorite":true},
                {"id":{"volume":1,"file":2},"path":"C:\\a","is_dir":true,"favorite":true}]}}"#,
        )
        .unwrap();
        let paths = |h: &History| h.usage.favorites().iter().map(|e| e.path.clone()).collect::<Vec<_>>();
        let (mut h, note) = load_history(&path, true);
        assert!(matches!(note, LoadNote::Loaded { .. }));
        assert_eq!(paths(&h), ["C:\\a", "C:\\b"]);
        let ids: Vec<_> = h.usage.favorites().iter().map(|e| e.id).collect();
        h.usage.move_favorite(ids[1], ids[0]);
        save_history(&path, &h).unwrap();
        assert_eq!(paths(&load_history(&path, true).0), ["C:\\b", "C:\\a"]);
    }

    #[test]
    fn tags_and_folders_survive_a_restart_and_only_tags_stay_without_history() {
        let dir = TempDir::new("history-tags");
        let path = dir.file("history.json");
        let mut h = History::default();
        apply_privacy(&mut h, true);
        let id = search_core::types::StableId { volume: 1, file: 1 };
        h.usage.change_tags(id, "C:\\a", false, &["work".into()], &[]);
        (0..9).for_each(|n| h.record_destination(&format!("D:\\{n}")));
        h.record_destination("d:\\8");
        assert_eq!(h.destinations.len(), MAX_DESTINATIONS);
        assert_eq!(h.destinations[..2], ["d:\\8", "D:\\7"]);
        save_history(&path, &h).unwrap();
        let (loaded, _) = load_history(&path, true);
        assert_eq!((loaded.usage.tags(), loaded.destinations), (h.usage.tags(), h.destinations));
        let (mut off, _) = load_history(&path, false);
        off.record_destination("D:\\x");
        assert_eq!((off.usage.tags().len(), off.destinations.len()), (1, 0));
    }

    #[test]
    fn corrupt_history_is_moved_aside() {
        let dir = TempDir::new("history-corrupt");
        let path = dir.file("history.json");
        fs::write(&path, b"not json").unwrap();
        let (h, note) = load_history(&path, true);
        assert!(h.queries.recent(10).is_empty());
        let LoadNote::Corrupt { moved_to: Some(moved), .. } = note else { panic!("expected a moved file") };
        assert_eq!(moved.file_name().unwrap(), "history.corrupt-1.json");
        assert_eq!(fs::read(&moved).unwrap(), b"not json");
    }

    #[test]
    fn clearing_deletes_the_files_set_aside() {
        let dir = TempDir::new("history-purge");
        let path = dir.file("history.json");
        let old = [dir.file("history.corrupt-1.json"), dir.file("history.corrupt-23.json")];
        let others = [dir.file("settings.corrupt-1.json"), dir.file("history.corrupt-x.json")];
        old.iter().chain(&others).for_each(|f| fs::write(f, b"secret query").unwrap());

        let (mut h, _) = load_history(&path, true);
        assert!(!h.purge);
        save_history(&path, &h).unwrap();
        assert!(old.iter().all(|f| f.exists()), "an ordinary save keeps them");
        clear_history(&mut h);
        save_history(&path, &h).unwrap();
        assert!(!old.iter().any(|f| f.exists()));
        assert!(others.iter().all(|f| f.exists()));
        assert!(!fs::read_to_string(&path).unwrap().contains("purge"));
    }

    #[test]
    fn a_purge_removes_abandoned_temporary_files() {
        let dir = TempDir::new("history-tmp");
        let path = dir.file("history.json");
        fs::write(dir.file(".history.json.4711.3.tmp"), "rust").unwrap();
        fs::write(dir.file(".settings.json.4711.3.tmp"), "other").unwrap();
        let mut h = History::default();
        save_history(&path, &h).unwrap();
        assert!(dir.file(".history.json.4711.3.tmp").exists(), "only when asked");
        clear_history(&mut h);
        save_history(&path, &h).unwrap();
        assert!(!dir.file(".history.json.4711.3.tmp").exists());
        assert!(dir.file(".settings.json.4711.3.tmp").exists());
    }

    #[test]
    fn loading_with_history_off_asks_for_a_purge() {
        let dir = TempDir::new("history-off");
        let path = dir.file("history.json");
        assert!(!load_history(&path, false).0.purge, "nothing on the disk");
        fs::write(&path, br#"{"version":1,"queries":{"queries":["rust"]}}"#).unwrap();
        let (h, _) = load_history(&path, false);
        assert!(h.purge && fs::read_to_string(&path).unwrap().contains("rust"));
        save_history(&path, &h).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("rust"));

        fs::write(&path, b"broken, with a query").unwrap();
        let (h, note) = load_history(&path, false);
        assert!(h.purge && matches!(note, LoadNote::Corrupt { .. }));
        save_history(&path, &h).unwrap();
        assert!(!dir.file("history.corrupt-1.json").exists());
    }

    #[test]
    fn schema_mismatch_is_corrupt_and_queries_are_cleaned() {
        let dir = TempDir::new("history-schema");
        let path = dir.file("history.json");
        fs::write(&path, br#"{"queries":{"queries":"oops"}}"#).unwrap();
        let (_, note) = load_history(&path, true);
        assert!(matches!(note, LoadNote::Corrupt { .. }));

        fs::write(&path, br#"{"version":1,"usage":{"entries":[],"enabled":true},"queries":{"queries":["A","a"," ","x\u0007"]}}"#).unwrap();
        let (h, _) = load_history(&path, true);
        assert_eq!(h.queries.recent(10), ["a"]);
    }

    #[test]
    fn version_zero_file_is_migrated() {
        let dir = TempDir::new("history-v0");
        let path = dir.file("history.json");
        fs::write(&path, br#"{"usage":{"entries":[],"enabled":true}}"#).unwrap();
        let (h, note) = load_history(&path, true);
        assert_eq!(note, LoadNote::Loaded { from_version: 0, migrated: true });
        assert_eq!(h.version, CURRENT_VERSION);
    }
}
