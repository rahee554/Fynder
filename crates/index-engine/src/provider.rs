//! Contract between the engine and whatever feeds it (NTFS MFT, directory walk, tests).
use parking_lot::Mutex;
use search_core::CancelToken;
use std::cell::RefCell;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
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
    /// This folder could not be read, or not to the end. Said only by [`Provider::scan_folder`].
    fn unread(&mut self, _folder: FileId) {}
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
    /// The access rights of folder `id` changed. Not listable: everything below it leaves the index
    /// and the folder stays. Listable: if the index has nothing below it, it is listed again.
    Listing {
        id: FileId,
        listable: bool,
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

    /// Told before each scan. True: a usable index is already being searched and the scan only checks
    /// it, so it should stay in the background (few threads, low I/O priority). Optional.
    fn quiet(&mut self, _checking_only: bool) {}

    /// Waits up to `timeout` for changes after `cursor` and appends them to `out`, oldest first.
    /// Must return early (within ~100 ms) once `cancel` fires. Must not spin or wake periodically
    /// while idle: a provider that sleeps in the kernel asks to be woken with [`on_interrupt`].
    fn poll(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome>;

    /// Pushes everything below one folder (absolute path, its id), for folders that were moved in
    /// from a place that is not indexed, and to compare a folder with the disk. An error if it was not
    /// read as far as possible. Optional.
    fn scan_folder(
        &mut self,
        _path: &[u16],
        _id: FileId,
        _sink: &mut dyn EntrySink,
        _cancel: &CancelToken,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

type Hook = Box<dyn Fn() + Send>;

/// How the engine wakes a provider that sleeps in the kernel. A [`CancelToken`] can only be polled,
/// so each worker thread has one of these, and a sleeping provider puts its wake-up call in it.
#[derive(Clone, Default)]
pub struct Interrupter(Arc<Mutex<Option<Hook>>>);

thread_local!(static CURRENT: RefCell<Option<Interrupter>> = const { RefCell::new(None) });

impl Interrupter {
    /// Makes this the one that [`on_interrupt`] uses on the calling thread.
    pub fn install(&self) {
        CURRENT.set(Some(self.clone()));
    }
    /// Call after the token has been cancelled.
    pub fn fire(&self) {
        if let Some(hook) = self.0.lock().as_ref() {
            hook();
        }
    }
}

/// Removes the wake-up call when dropped.
pub struct HookGuard(Option<Interrupter>);

impl Drop for HookGuard {
    fn drop(&mut self) {
        if let Some(i) = &self.0 {
            *i.0.lock() = None;
        }
    }
}

/// Runs `hook` on every interrupt of this thread's worker while the guard lives. Look at the token
/// after this call and before sleeping. Does nothing on a thread without an [`Interrupter`].
pub fn on_interrupt(hook: impl Fn() + Send + 'static) -> HookGuard {
    let current = CURRENT.with_borrow(Clone::clone);
    if let Some(i) = &current {
        *i.0.lock() = Some(Box::new(hook));
    }
    HookGuard(current)
}

/// Which folders are left out of an index. Applied by the engine's builder and to live changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Exclusions {
    /// Absolute folder paths, case-insensitive.
    pub paths: Vec<String>,
    /// Folder names anywhere, case-insensitive (`node_modules`).
    pub names: Vec<String>,
    /// Leave out the content of dependency, build and version control folders and the run-time files
    /// of program packages (see [`crate::smart`]). On by default.
    pub smart: bool,
}

impl Default for Exclusions {
    fn default() -> Self {
        Exclusions { paths: Vec::new(), names: Vec::new(), smart: true }
    }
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
