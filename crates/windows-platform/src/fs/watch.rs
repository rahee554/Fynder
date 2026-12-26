//! Live changes through `ReadDirectoryChanges[Ex]W` on the root.
//!
//! One overlapped read is always pending. Completed buffers are copied aside and the read is armed
//! again at once; they are turned into changes in `poll`.
use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use index_engine::provider::{Change, Cursor, Exclusions, FileId, OwnedEntry, PollOutcome, VolumeInfo};
use index_engine::smart;
use search_core::{flags, CancelToken};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    FileAttributeTagInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, ReadDirectoryChangesExW,
    ReadDirectoryChangesW, ReadDirectoryNotifyExtendedInformation, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_TAG_INFO, FILE_NOTIFY_CHANGE,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::filter::{extend_hash, folded, synthetic_id, Closed, Filter, FNV_SEED};
use super::nt::{self, Class};
use super::provider::ChangeStream;
use super::wake::Wake;

const BUFFER: usize = 64 * 1024; // the most SMB accepts
/// Bytes kept while nobody polls (during a scan) before giving up. Counted in bytes because one
/// read may carry a single notification.
const BACKLOG: usize = 8 * 1024 * 1024;
/// Changes that one poll hands out before it leaves the rest for the next one. A read or a folder
/// that is begun is finished, so a poll can give somewhat more.
const CHANGES: usize = 4096;
/// FILE_NAME | DIR_NAME | ATTRIBUTES | SIZE | LAST_WRITE | CREATION
const NOTIFY: FILE_NOTIFY_CHANGE = FILE_NOTIFY_CHANGE(0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x40);

const ADDED: u32 = 1;
const REMOVED: u32 = 2;
const RENAMED_OLD: u32 = 4;
const RENAMED_NEW: u32 = 5;

const ERROR_NOTIFY_ENUM_DIR: i32 = 1022;
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// The pending read and everything the kernel writes into.
struct Listen {
    dir: OwnedHandle,
    event: OwnedHandle,
    overlapped: Box<OVERLAPPED>,
    buffer: Vec<u64>,
    armed: bool,
}

// SAFETY: the raw pointers inside OVERLAPPED refer to this object's own heap allocations, and the
// handles may be used from any thread.
unsafe impl Send for Listen {}

impl Listen {
    fn open(root: &str, extended: &mut bool) -> io::Result<Listen> {
        let dir = nt::open_path(
            &nt::verbatim(root, &[]),
            nt::LIST_DIRECTORY,
            nt::BACKUP_SEMANTICS | nt::OVERLAPPED_IO,
        )?;
        // SAFETY: an unnamed manual reset event with default security.
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(nt::win_error)?;
        // SAFETY: a fresh handle that nothing else owns.
        let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
        let mut listen =
            Listen { dir, event, overlapped: Box::default(), buffer: vec![0; BUFFER / 8], armed: false };
        listen.arm(extended)?;
        Ok(listen)
    }

    fn arm(&mut self, extended: &mut bool) -> io::Result<()> {
        *self.overlapped = OVERLAPPED { hEvent: nt::handle(&self.event), ..Default::default() };
        let (dir, data) = (nt::handle(&self.dir), self.buffer.as_mut_ptr().cast());
        let overlapped: *mut OVERLAPPED = &mut *self.overlapped;
        // SAFETY (both calls): the buffer and OVERLAPPED are heap allocations owned by `self`, which
        // cancels and waits for the read before freeing them.
        let result = unsafe {
            if *extended {
                ReadDirectoryChangesExW(
                    dir,
                    data,
                    BUFFER as u32,
                    true,
                    NOTIFY,
                    None,
                    Some(overlapped),
                    None,
                    ReadDirectoryNotifyExtendedInformation,
                )
            } else {
                ReadDirectoryChangesW(dir, data, BUFFER as u32, true, NOTIFY, None, Some(overlapped), None)
            }
        };
        match result.map_err(nt::win_error) {
            Ok(()) => {
                self.armed = true;
                Ok(())
            }
            // INVALID_FUNCTION, NOT_SUPPORTED, INVALID_PARAMETER: no extended records here.
            Err(e) if *extended && matches!(e.raw_os_error(), Some(1 | 50 | 87)) => {
                *extended = false;
                self.arm(extended)
            }
            Err(e) => Err(e),
        }
    }

    /// `None`: nothing has arrived. `Some(Ok(empty))`: the kernel buffer overflowed.
    fn take(&mut self) -> Option<io::Result<Vec<u64>>> {
        // SAFETY: a valid event handle.
        let signal = unsafe { WaitForSingleObject(nt::handle(&self.event), 0) };
        if signal == WAIT_TIMEOUT {
            return None;
        }
        if signal != WAIT_OBJECT_0 {
            return Some(Err(io::Error::last_os_error()));
        }
        let mut bytes = 0u32;
        // SAFETY: the same handle and OVERLAPPED the read was started with.
        let done =
            unsafe { GetOverlappedResult(nt::handle(&self.dir), &*self.overlapped, &mut bytes, false) };
        self.armed = false;
        match done.map_err(nt::win_error) {
            Ok(()) => {
                let words = (bytes as usize).min(BUFFER).div_ceil(8);
                Some(Ok(self.buffer[..words].to_vec()))
            }
            Err(e) if e.raw_os_error() == Some(ERROR_NOTIFY_ENUM_DIR) => Some(Ok(Vec::new())),
            Err(e) => Some(Err(e)),
        }
    }
}

impl Drop for Listen {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut bytes = 0;
        // SAFETY: cancels our own read and waits until the kernel has let go of the buffer.
        unsafe {
            let _ = CancelIoEx(nt::handle(&self.dir), Some(&*self.overlapped));
            let _ = GetOverlappedResult(nt::handle(&self.dir), &*self.overlapped, &mut bytes, true);
        }
    }
}

enum State {
    Idle,
    Watching(Box<Listen>),
    Offline { retry_at: Instant, delay: Duration },
}

/// One raw notification.
struct Event {
    action: u32,
    path: Vec<u16>,
    /// Present with extended records.
    meta: Option<Meta>,
}

#[derive(Clone, Copy)]
struct Meta {
    id: FileId,
    parent: FileId,
    attributes: u32,
    reparse_tag: u32,
    size: u64,
    modified: i64,
}

impl Meta {
    fn is_real_folder(&self) -> bool {
        self.attributes & nt::ATTR_DIRECTORY != 0
            && (self.attributes & nt::ATTR_REPARSE == 0 || nt::is_cloud_tag(self.reparse_tag))
    }
}

fn parse(buffer: &[u64], extended: bool, out: &mut Vec<Event>) {
    let bytes: Vec<u8> = buffer.iter().flat_map(|w| w.to_le_bytes()).collect();
    let u32_at = |o: usize| bytes.get(o..o + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes);
    let u64_at = |o: usize| u64::from(u32_at(o)) | u64::from(u32_at(o + 4)) << 32;
    // FILE_NOTIFY_EXTENDED_INFORMATION or FILE_NOTIFY_INFORMATION
    let (length_at, name_at) = if extended { (80, 84) } else { (8, 12) };
    let mut at = 0;
    loop {
        let length = u32_at(at + length_at) as usize;
        let Some(name) = bytes.get(at + name_at..at + name_at + length) else {
            return;
        };
        if !name.is_empty() {
            out.push(Event {
                action: u32_at(at + 4),
                path: name.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect(),
                meta: extended.then(|| Meta {
                    id: u64_at(at + 64),
                    parent: u64_at(at + 72),
                    attributes: u32_at(at + 56),
                    reparse_tag: u32_at(at + 60),
                    size: u64_at(at + 48),
                    modified: u64_at(at + 16) as i64,
                }),
            });
        }
        match u32_at(at) as usize {
            0 => return,
            next => at += next,
        }
    }
}

fn components(path: &[u16]) -> impl Iterator<Item = &[u16]> {
    path.split(|&c| c == u16::from(b'\\'))
}

fn path_hash(path: &[u16]) -> u64 {
    components(path).fold(FNV_SEED, |h, c| extend_hash(h, &folded(c)))
}

/// The entry for `path`; the id falls back to the path hash.
fn entry(path: &[u16], meta: &Meta) -> OwnedEntry {
    let flags = nt::record_flags(meta.attributes, meta.reparse_tag);
    OwnedEntry {
        id: match meta.id {
            0 | u64::MAX => synthetic_id(path_hash(path)),
            id => id,
        },
        parent: meta.parent,
        name: components(path).last().unwrap_or_default().to_vec(),
        size: (flags & flags::DIR == 0).then_some(meta.size),
        modified: nt::unix_time(meta.modified),
        flags,
    }
}

pub struct Watcher {
    info: VolumeInfo,
    filter: Filter,
    exclusions: Exclusions,
    state: State,
    pub(super) extended: bool,
    backlog: VecDeque<Vec<u64>>,
    /// Bytes in `backlog`.
    held: usize,
    /// Folders that appeared whole and are still to be listed, parents before children.
    trees: VecDeque<Vec<u16>>,
    pub(super) limit: usize,
    lost: bool,
    /// Made by the first poll.
    wake: Option<Wake>,
}

impl Watcher {
    pub fn new(info: VolumeInfo, exclusions: &Exclusions) -> Self {
        Watcher {
            filter: Filter::new(exclusions, &info.root),
            // Only the switch is needed from these, for a thread without the engine's policy.
            exclusions: Exclusions { smart: exclusions.smart, ..Default::default() },
            info,
            state: State::Idle,
            extended: true,
            backlog: VecDeque::new(),
            held: 0,
            trees: VecDeque::new(),
            limit: CHANGES,
            lost: false,
            wake: None,
        }
    }

    fn start(&mut self) -> io::Result<()> {
        let listen = Listen::open(&self.info.root, &mut self.extended)?;
        self.state = State::Watching(Box::new(listen));
        Ok(())
    }

    /// Drops everything not yet handed out, and the memory it was held in.
    fn forget(&mut self) {
        (self.backlog, self.held, self.trees) = (VecDeque::new(), 0, VecDeque::new());
    }

    fn go_offline(&mut self, delay: Duration) {
        self.forget();
        self.state = State::Offline { retry_at: Instant::now() + delay, delay };
    }

    /// Moves completed reads into the backlog.
    fn drain(&mut self) {
        let State::Watching(listen) = &mut self.state else {
            return;
        };
        // Bounded, so that a folder under constant change can not keep the caller here.
        for _ in 0..256 {
            let Some(result) = listen.take() else {
                return;
            };
            let ok = result.and_then(|buffer| {
                if buffer.is_empty() || self.held + buffer.len() * 8 > BACKLOG {
                    self.lost = true;
                } else {
                    self.held += buffer.len() * 8;
                    self.backlog.push_back(buffer);
                }
                listen.arm(&mut self.extended)
            });
            if ok.is_err() {
                self.go_offline(Duration::from_secs(1));
                return;
            }
        }
    }

    fn path_of(&self, relative: &[u16]) -> Vec<u16> {
        nt::verbatim(&self.info.root, relative)
    }

    /// Current state of a file, for file systems whose notifications carry names only.
    fn stat(&self, relative: &[u16]) -> Option<Meta> {
        let file = nt::open_path(
            &self.path_of(relative),
            nt::READ_ATTRIBUTES,
            nt::BACKUP_SEMANTICS | nt::OPEN_REPARSE_POINT | nt::OPEN_NO_RECALL,
        )
        .ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: valid handle and out structure.
        unsafe { GetFileInformationByHandle(nt::handle(&file), &mut info) }.ok()?;
        let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
        if info.dwFileAttributes & nt::ATTR_REPARSE != 0 {
            // SAFETY: the out structure is passed with its size.
            let _ = unsafe {
                GetFileInformationByHandleEx(
                    nt::handle(&file),
                    FileAttributeTagInfo,
                    (&raw mut tag).cast(),
                    size_of_val(&tag) as u32,
                )
            };
        }
        let join = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
        Some(Meta {
            id: join(info.nFileIndexHigh, info.nFileIndexLow),
            parent: 0,
            attributes: info.dwFileAttributes,
            reparse_tag: tag.ReparseTag,
            size: join(info.nFileSizeHigh, info.nFileSizeLow),
            modified: join(info.ftLastWriteTime.dwHighDateTime, info.ftLastWriteTime.dwLowDateTime) as i64,
        })
    }

    /// A folder that appears whole (moved in, or renamed without ids) raises one notification, so
    /// its contents are listed here, parents before children, until `out` reaches `until`.
    fn list_trees(&mut self, out: &mut Vec<Change>, until: usize, cancel: &CancelToken) {
        if self.trees.is_empty() {
            return;
        }
        let mut buf = vec![0u64; BUFFER / 8];
        let mut class = Class::IdFull;
        let closed = Closed::new(&self.exclusions, &self.info.root);
        while out.len() < until && !cancel.is_cancelled() {
            let Some(folder) = self.trees.pop_front() else {
                self.trees = VecDeque::new();
                return;
            };
            if self.filter.excludes(components(&folder)) || closed.by_name(components(&folder)) {
                continue;
            }
            let Ok(dir) = nt::open_path(
                &self.path_of(&folder),
                nt::LIST_DIRECTORY,
                nt::BACKUP_SEMANTICS | nt::OPEN_NO_RECALL,
            ) else {
                continue;
            };
            let trees = &mut self.trees;
            // A failed listing means the folder is changing; more notifications will follow.
            let _ = nt::list(
                &dir,
                &mut class,
                &mut buf,
                || !cancel.is_cancelled(),
                |e| {
                    let mut path = folder.clone();
                    path.push(u16::from(b'\\'));
                    path.extend_from_slice(e.name);
                    let meta = Meta {
                        id: e.id,
                        parent: 0,
                        attributes: e.attributes,
                        reparse_tag: e.reparse_tag,
                        size: e.size,
                        modified: e.modified,
                    };
                    out.push(Change::UpsertPath { entry: entry(&path, &meta), path: path.clone() });
                    if meta.is_real_folder() {
                        trees.push_back(path);
                    }
                },
            );
        }
    }

    /// The events of as many reads as make up one poll's worth. A removal at the end stays with the
    /// read after it, where the other half of a move would be.
    fn next_events(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Some(buffer) = self.backlog.pop_front() {
            self.held -= buffer.len() * 8;
            parse(&buffer, self.extended, &mut events);
            let half = events.last().is_some_and(|e| matches!(e.action, REMOVED | RENAMED_OLD));
            if events.len() >= self.limit && (!half || events.len() >= self.limit * 2) {
                break;
            }
        }
        if self.backlog.is_empty() {
            self.backlog = VecDeque::new();
        }
        events
    }

    /// Folders still to be listed keep their place when a folder above them is moved.
    fn follow_move(&mut self, from: &[u16], to: &[u16]) {
        for folder in &mut self.trees {
            let below = folder.strip_prefix(from);
            if let Some(rest) = below.filter(|r| r.first().is_none_or(|&c| c == u16::from(b'\\'))) {
                *folder = [to, rest].concat();
            }
        }
    }

    fn translate(&mut self, mut events: Vec<Event>, out: &mut Vec<Change>) {
        // What happens below an excluded or closed folder is not indexed, so it did not happen.
        let closed = Closed::new(&self.exclusions, &self.info.root);
        events.retain(|e| {
            let above = components(&e.path).count() - 1;
            !self.filter.excludes(components(&e.path).take(above))
                && !closed.by_name(components(&e.path).take(above))
        });
        // A move is a removal and an addition of the same file id (a rename, likewise).
        let mut removals: HashMap<FileId, usize> = HashMap::new();
        let mut moved_from = HashSet::new();
        let mut moves = HashMap::new();
        for (i, e) in events.iter().enumerate() {
            let Some(id) = e.meta.map(|m| m.id).filter(|&id| id != 0 && id != u64::MAX) else {
                continue;
            };
            match e.action {
                REMOVED | RENAMED_OLD => {
                    removals.insert(id, i);
                }
                ADDED | RENAMED_NEW => {
                    if let Some(old) = removals.remove(&id) {
                        // A formerly excluded or closed folder has no indexed children to keep, so
                        // it is listed again. One that may have been closed by what was beside it
                        // counts as such: only the engine knows.
                        let was = &events[old].path;
                        let beside = |name| closed.on && smart::sibling_evidence(&folded(name)) != 0;
                        if !self.filter.excludes(components(was))
                            && !closed.by_name(components(was))
                            && !components(was).last().is_some_and(beside)
                        {
                            moved_from.insert(old);
                            moves.insert(i, old);
                        }
                    }
                }
                _ => {}
            }
        }
        for (i, e) in events.iter().enumerate() {
            match e.action {
                REMOVED | RENAMED_OLD => {
                    if !moved_from.contains(&i) {
                        out.push(Change::DeletePath { path: e.path.clone() });
                    }
                }
                action => {
                    let Some(meta) = e.meta.or_else(|| self.stat(&e.path)) else {
                        continue;
                    };
                    let mut entry = entry(&e.path, &meta);
                    if let Some(&old) = moves.get(&i) {
                        if components(&e.path).count() == 1 {
                            // A network drive has a made-up root id, unlike the one in the event.
                            entry.parent = self.info.root_id;
                        }
                        out.push(Change::Upsert(entry));
                        self.follow_move(&events[old].path, &e.path);
                        continue;
                    }
                    let change = Change::UpsertPath { path: e.path.clone(), entry };
                    // Writes come in bursts for the same file.
                    match out.last_mut() {
                        Some(Change::UpsertPath { path, entry: last })
                            if *path == e.path && action != ADDED =>
                        {
                            if let Change::UpsertPath { entry, .. } = change {
                                *last = entry;
                            }
                        }
                        _ => out.push(change),
                    }
                    if matches!(action, ADDED | RENAMED_NEW) && meta.is_real_folder() {
                        self.trees.push_back(e.path.clone());
                    }
                }
            }
        }
    }
}

impl ChangeStream for Watcher {
    fn head(&mut self) -> io::Result<Option<Cursor>> {
        self.drain();
        if !matches!(self.state, State::Watching(_)) {
            self.start()?;
        }
        // The scan that follows covers everything seen so far.
        self.forget();
        self.lost = false;
        Ok(None)
    }

    fn pump(&mut self) {
        self.drain();
    }

    fn poll(
        &mut self,
        _cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome> {
        let deadline = Instant::now() + timeout;
        let before = out.len();
        if self.wake.is_none() {
            self.wake = Some(Wake::new()?);
        }
        loop {
            match self.state {
                State::Idle => {
                    // Not watching yet: whatever happened before now is unknown.
                    return Ok(match self.start() {
                        Ok(()) => PollOutcome::Lost,
                        Err(_) => {
                            self.go_offline(Duration::from_secs(1));
                            PollOutcome::Offline
                        }
                    });
                }
                State::Offline { retry_at, delay } => {
                    let now = Instant::now();
                    if now >= retry_at {
                        if self.start().is_ok() {
                            self.lost = false;
                            return Ok(PollOutcome::Lost);
                        }
                        self.go_offline((delay * 2).min(MAX_BACKOFF));
                    }
                    if now >= deadline || cancel.is_cancelled() {
                        return Ok(PollOutcome::Offline);
                    }
                    if let Some(wake) = &self.wake {
                        wake.wait(None, deadline.min(retry_at.max(now)), cancel)?;
                    }
                }
                State::Watching(_) => {
                    self.drain();
                    if std::mem::take(&mut self.lost) {
                        self.forget();
                        return Ok(PollOutcome::Lost);
                    }
                    let until = before + self.limit;
                    if !self.backlog.is_empty() {
                        let events = self.next_events();
                        self.translate(events, out);
                    }
                    // Folders are listed once every event read so far is applied: a rename among
                    // them moves a folder that is still to be listed.
                    if self.backlog.is_empty() {
                        self.list_trees(out, until, cancel);
                    }
                    let now = Instant::now();
                    if out.len() > before || now >= deadline || cancel.is_cancelled() {
                        return Ok(PollOutcome::Ok);
                    }
                    if !self.backlog.is_empty() || !self.trees.is_empty() {
                        continue;
                    }
                    if let (State::Watching(listen), Some(wake)) = (&self.state, &self.wake) {
                        wake.wait(Some(nt::handle(&listen.event)), deadline, cancel)?;
                    }
                }
            }
        }
    }
}
