//! Contract between the engine and whatever feeds it (NTFS MFT, directory walk, tests).
use search_core::CancelToken;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

/// Id of the volume root or indexed root folder itself.
/// Providers report the root's real id through [`VolumeInfo::root_id`].
pub type FileId = u64;

/// Set on ids that a provider made up (path hash) because the file system has no stable ones.
pub const SYNTHETIC_ID: u64 = 1 << 63;

#[derive(Clone, Debug, PartialEq)]
pub struct VolumeInfo {
    /// Stable identity: hash of the volume GUID path, or of the folded root path for custom roots.
    pub key: u64,
    /// Root path without trailing separator: `C:`, `E:\Shared`, `\\nas\media`.
    pub root: String,
    pub root_id: FileId,
    pub label: String,
    /// `NTFS`, `ReFS`, `exFAT`…
    pub file_system: String,
    pub removable: bool,
    pub network: bool,
}

impl VolumeInfo {
    /// A whole drive (`E:`) as opposed to a folder or share.
    pub fn is_drive(&self) -> bool {
        matches!(self.root.as_bytes(), [l, b':'] if l.is_ascii_alphabetic())
    }
}

/// One name of one file. Hard links yield one entry per name with the same `id`.
#[derive(Clone, Copy, Debug)]
pub struct RawEntry<'a> {
    pub id: FileId,
    pub parent: FileId,
    /// UTF-16 as stored on disk, may be ill-formed.
    pub name: &'a [u16],
    pub size: Option<u64>,
    /// Unix seconds of the last write.
    pub modified: Option<i64>,
    /// `search_core::flags`. A source that reads past access rights (the MFT) must set `UNLISTED` on
    /// every folder the user can not list: the builder keeps that folder's name, as its parent shows
    /// it, and drops everything below it, in whatever order the entries arrive.
    pub flags: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OwnedEntry {
    pub id: FileId,
    pub parent: FileId,
    pub name: Vec<u16>,
    pub size: Option<u64>,
    pub modified: Option<i64>,
    pub flags: u8,
}

/// Receives entries in any order; a parent may come after its children. The root itself is not
/// pushed. Entries whose parent never shows up are dropped by the builder.
pub trait EntrySink {
    fn push(&mut self, e: RawEntry<'_>);
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// Full new state of a file: created, renamed, moved or modified. An existing record with this
    /// id is replaced; a moved folder keeps its children.
    Upsert(OwnedEntry),
    /// The file is gone, with everything below it.
    Delete(FileId),
    /// For watchers that only know paths. `path` is relative to the root, `\` separated.
    /// `entry.parent` is ignored: the engine resolves it, and drops the change if the parent folder
    /// is unknown.
    UpsertPath {
        path: Vec<u16>,
        entry: OwnedEntry,
    },
    DeletePath {
        path: Vec<u16>,
    },
}

/// Position in the volume's change stream. Persisted with the snapshot it belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub journal_id: u64,
    pub next: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScanOutcome {
    /// Taken **before** the scan started, so that changes made during the scan are replayed.
    /// `None`: the provider has no persistent change stream; the engine rescans at next start.
    pub cursor: Option<Cursor>,
    /// False when cancelled or cut short: the engine keeps the previous index.
    pub complete: bool,
    /// Folders that could not be read (access denied and the like), `UNLISTED` ones included.
    pub skipped: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollOutcome {
    /// `out` holds zero or more changes and the cursor was advanced past them.
    Ok,
    /// Changes were lost (journal wrapped, recreated or buffer overflow): a rescan is needed.
    Lost,
    /// The volume or share is not there right now. Existing data is kept and marked offline.
    Offline,
}

/// Feeds one volume. Used by exactly one worker thread.
pub trait Provider: Send {
    fn info(&self) -> &VolumeInfo;

    /// Full enumeration. `progress` gets the running number of entries at least every ~50k entries.
    fn scan(
        &mut self,
        sink: &mut dyn EntrySink,
        progress: &dyn Fn(u64),
        cancel: &CancelToken,
    ) -> io::Result<ScanOutcome>;

    /// Waits up to `timeout` for changes after `cursor` and appends them to `out`, oldest first.
    /// Must return early (within ~250 ms) once `cancel` fires. Must not spin while idle.
    fn poll(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome>;

    /// Pushes everything below one folder (absolute path, its id), for folders that were moved in
    /// from a place that is not indexed. Optional.
    fn scan_folder(
        &mut self,
        _path: &[u16],
        _id: FileId,
        _sink: &mut dyn EntrySink,
        _cancel: &CancelToken,
    ) -> io::Result<()> {
        Ok(())
    }
}

/// Which folders are left out of an index. Applied by the engine's builder and to live changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exclusions {
    /// Absolute folder paths, case-insensitive.
    pub paths: Vec<String>,
    /// Folder names anywhere, case-insensitive (`node_modules`).
    pub names: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Folder for snapshot files, created if missing.
    pub data_dir: PathBuf,
    pub exclusions: Exclusions,
    /// Folders (absolute) whose content ranks higher or lower.
    pub high_priority: Vec<String>,
    pub low_priority: Vec<String>,
    /// Worker threads for one search; 0 picks a default from the CPU count.
    pub search_threads: usize,
}
