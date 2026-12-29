//! Parallel directory walk: the first scan without elevation.
//!
//! Worker threads share one LIFO stack of folders. Each opens a folder relative to its parent's
//! handle, lists it into a large buffer and hands batches of entries to the calling thread, which
//! alone talks to the sink.
use std::io;
use std::os::windows::io::OwnedHandle;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, RecvTimeoutError, Sender};
use index_engine::provider::{EntrySink, Exclusions, FileId, RawEntry, ScanOutcome, VolumeInfo};
use index_engine::smart;
use parking_lot::{Condvar, Mutex};
use search_core::text::wide_to_wtf8;
use search_core::{flags, CancelToken};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
};

use super::filter::{extend_hash, folded, synthetic_id, Closed, Filter, Trail, FNV_SEED};
use super::nt::{self, Class};

/// `(folder name, depth of its parent; the root is 0)` → leave the folder's contents unread.
pub type Skip<'a> = &'a (dyn Fn(&[u16], usize) -> bool + Sync);

static NO_EXCLUSIONS: Exclusions = Exclusions { paths: Vec::new(), names: Vec::new(), smart: true };

/// An excluded, skipped or closed folder is still reported itself; only its contents are not read.
/// Of a folder that its own files show to be closed (`pyvenv.cfg`), those files are still reported
/// and its sub folders are not read.
#[derive(Clone, Copy)]
pub struct WalkOptions<'a> {
    /// 0 picks by CPU count and drive type.
    pub threads: usize,
    pub exclusions: &'a Exclusions,
    pub skip: Option<Skip<'a>>,
    /// The walk only checks an index that is already in use: low CPU and I/O priority, and few
    /// threads when `threads` is 0.
    pub background: bool,
}

impl Default for WalkOptions<'_> {
    fn default() -> Self {
        WalkOptions { threads: 0, exclusions: &NO_EXCLUSIONS, skip: None, background: false }
    }
}

/// How folders are opened and listed. Anything but the default exists for measurement.
#[derive(Clone, Copy, Debug)]
pub(super) struct Method {
    pub class: Class,
    pub buffer: usize,
    #[cfg(test)]
    pub open: super::tests::Open,
}

impl Default for Method {
    fn default() -> Self {
        Method {
            class: Class::IdFull,
            buffer: 64 * 1024,
            #[cfg(test)]
            open: super::tests::Open::Relative,
        }
    }
}

struct Job {
    /// `None` for the root, which is opened before the workers start.
    parent: Option<Arc<OwnedHandle>>,
    name: Box<[u16]>,
    id: FileId,
    hash: u64,
    trail: Trail,
    /// Place among the paths that are never closed.
    kept: Trail,
    depth: u32,
    cloud: bool,
    #[cfg(test)]
    path: Vec<u16>,
}

struct Ent {
    id: FileId,
    parent: FileId,
    start: u32,
    len: u16,
    flags: u8,
    size: u64,
    modified: i64,
}

#[derive(Default)]
struct Batch {
    names: Vec<u16>,
    entries: Vec<Ent>,
}

impl Batch {
    fn clear(&mut self) {
        self.names.clear();
        self.entries.clear();
    }
}

/// Entries handed over at once, also from the middle of a huge folder.
const BATCH: usize = 4096;
/// Full batches waiting for the consumer, at most. It is far faster than the disk.
const IN_FLIGHT: usize = 8;
/// Someone watches the number of items: on a slow disk it moves this often, not only per batch.
const REPORT_EVERY: Duration = Duration::from_secs(1);

/// The calling thread is in background mode (low CPU, I/O and memory priority) until dropped.
pub(super) struct Background(bool);

impl Background {
    pub fn begin(wanted: bool) -> Self {
        // SAFETY: changes only the calling thread; the pseudo handle is always valid.
        let on =
            wanted && unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok();
        Background(on)
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: as in `begin`, on the same thread.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
        }
    }
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    /// Folders queued or being listed; the walk ends at 0.
    outstanding: usize,
    waiting: usize,
    stop: bool,
    /// Most folders queued at once, for measurement.
    #[cfg(test)]
    peak: usize,
}

struct Shared<'a> {
    queue: Mutex<Queue>,
    wake: Condvar,
    skipped: AtomicU64,
    /// Which ones, if only a folder is walked.
    unread: Option<Mutex<Vec<FileId>>>,
    /// The volume itself errored somewhere.
    failed: AtomicBool,
    filter: Filter,
    closed: Closed,
    skip: Option<Skip<'a>>,
    cancel: &'a CancelToken,
    method: Method,
    background: bool,
    /// Batches that the consumer has emptied, to be filled again.
    spare: Mutex<Vec<Batch>>,
}

impl Shared<'_> {
    fn stop(&self) {
        self.queue.lock().stop = true;
        self.wake.notify_all();
    }

    fn pop(&self) -> Option<Job> {
        let mut q = self.queue.lock();
        loop {
            if q.stop || q.outstanding == 0 {
                return None;
            }
            if let Some(job) = q.jobs.pop() {
                return Some(job);
            }
            q.waiting += 1;
            self.wake.wait(&mut q);
            q.waiting -= 1;
        }
    }

    /// Retires one folder, queues its children and keeps one of them for the caller.
    fn done(&self, children: &mut Vec<Job>) -> Option<Job> {
        let mut q = self.queue.lock();
        q.outstanding += children.len();
        q.outstanding -= 1;
        let next = if q.stop { None } else { children.pop() };
        for _ in 0..children.len().min(q.waiting) {
            self.wake.notify_one();
        }
        q.jobs.append(children);
        #[cfg(test)]
        {
            q.peak = q.peak.max(q.jobs.len());
        }
        if q.outstanding == 0 {
            self.wake.notify_all();
        }
        next
    }

    fn fail(&self, folder: FileId, status: i32) {
        if nt::is_device_gone(status) {
            self.failed.store(true, Relaxed);
        }
        if !nt::is_vanished(status) {
            self.skipped.fetch_add(1, Relaxed);
            if let Some(unread) = &self.unread {
                unread.lock().push(folder);
            }
        }
    }

    fn open(&self, job: &Job) -> Result<OwnedHandle, i32> {
        #[cfg(test)]
        if self.method.open != super::tests::Open::Relative {
            return super::tests::open_variant(self.method.open, job.parent.as_deref(), job.id, &job.path);
        }
        match &job.parent {
            Some(parent) => nt::open_child(parent, &job.name, job.cloud),
            None => Err(nt::STATUS_ACCESS_DENIED),
        }
    }

    /// Hands `batch` to the consumer and leaves an empty one. Stops the walk if nobody takes it.
    fn send(&self, batch: &mut Batch, out: &Sender<Batch>) -> bool {
        let empty = self.spare.lock().pop().unwrap_or_default();
        let sent = out.send(std::mem::replace(batch, empty)).is_ok();
        if !sent {
            self.stop();
        }
        sent
    }

    #[allow(clippy::too_many_arguments)]
    fn list(
        &self,
        dir: Arc<OwnedHandle>,
        job: &Job,
        class: &mut Class,
        buf: &mut [u64],
        batch: &mut Batch,
        out: &Sender<Batch>,
        children: &mut Vec<Job>,
    ) {
        // What the files of this folder say about it and its sub folders.
        let mut markers = 0;
        let mut name_of_file = Vec::new();
        // Sub folders that are closed if a file beside them says so, with what it has to say.
        let mut doubtful: Vec<(usize, smart::Marks)> = Vec::new();
        let result = nt::list(
            &dir,
            class,
            buf,
            || !self.cancel.is_cancelled(),
            |e| {
                let is_dir = e.attributes & nt::ATTR_DIRECTORY != 0;
                let descend =
                    is_dir && (e.attributes & nt::ATTR_REPARSE == 0 || nt::is_cloud_tag(e.reparse_tag));
                let real = e.id != 0 && e.id != u64::MAX;
                let name = (is_dir || !real).then(|| folded(e.name));
                let hash = name.as_deref().map_or(0, |n| extend_hash(job.hash, n));
                let id = if real { e.id } else { synthetic_id(hash) };
                batch.entries.push(Ent {
                    id,
                    parent: job.id,
                    start: batch.names.len() as u32,
                    len: e.name.len() as u16,
                    flags: nt::record_flags(e.attributes, e.reparse_tag),
                    size: e.size,
                    modified: e.modified,
                });
                batch.names.extend_from_slice(e.name);
                if batch.entries.len() >= BATCH {
                    self.send(batch, out);
                }
                if !is_dir && self.closed.on {
                    name_of_file.clear();
                    wide_to_wtf8(e.name, &mut name_of_file);
                    markers |= smart::marker(&name_of_file);
                }
                if !descend {
                    return;
                }
                let (excluded, trail) = self.filter.enter(job.trail, name.as_deref().unwrap_or_default());
                if excluded || self.skip.is_some_and(|skip| skip(e.name, job.depth as usize)) {
                    return;
                }
                let name = name.as_deref().unwrap_or_default();
                let kept = self.closed.enter(job.kept, name);
                if self.closed.on && kept.is_none() {
                    if smart::closed_by_name(name) {
                        return;
                    }
                    let evidence = smart::sibling_evidence(name);
                    if evidence != 0 {
                        doubtful.push((children.len(), evidence));
                    }
                }
                children.push(Job {
                    parent: Some(dir.clone()),
                    name: e.name.into(),
                    id,
                    hash,
                    trail,
                    kept,
                    depth: job.depth + 1,
                    cloud: e.attributes & nt::ATTR_REPARSE != 0,
                    #[cfg(test)]
                    path: super::tests::child_path(&job.path, e.name),
                });
            },
        );
        // Only now are all files of the folder seen. The root is never closed.
        if markers & smart::OWN != 0 && job.depth > 0 && job.kept.is_none() {
            children.clear();
        }
        for &(at, evidence) in doubtful.iter().rev() {
            if markers & evidence != 0 && at < children.len() {
                children.remove(at);
            }
        }
        if let Err(status) = result {
            self.fail(job.id, status);
        }
    }

    fn work(&self, root: Option<(Job, Arc<OwnedHandle>)>, out: Sender<Batch>) {
        let _background = Background::begin(self.background);
        let mut buf = vec![0u64; self.method.buffer / 8];
        let mut class = self.method.class;
        let mut batch = Batch::default();
        let mut children = Vec::new();
        let mut next = None;
        let mut sent = Instant::now();
        if let Some((job, dir)) = root {
            self.list(dir, &job, &mut class, &mut buf, &mut batch, &out, &mut children);
            next = self.done(&mut children);
        }
        loop {
            // Hand over what is there before going idle and once a second, so progress keeps moving.
            if !batch.entries.is_empty() {
                let idle = next.is_none() && self.queue.lock().jobs.is_empty();
                if idle || sent.elapsed() >= REPORT_EVERY {
                    if !self.send(&mut batch, &out) {
                        return;
                    }
                    sent = Instant::now();
                }
            }
            let Some(job) = next.take().or_else(|| self.pop()) else {
                break;
            };
            if self.cancel.is_cancelled() {
                self.stop();
                return;
            }
            match self.open(&job) {
                Ok(dir) => {
                    self.list(Arc::new(dir), &job, &mut class, &mut buf, &mut batch, &out, &mut children)
                }
                Err(status) => self.fail(job.id, status),
            }
            next = self.done(&mut children);
        }
        if !batch.entries.is_empty() {
            let _ = out.send(batch);
        }
    }
}

/// Spinning disks lose by seeking between many readers. Asking needs no privilege.
fn seek_penalty(root: &str) -> bool {
    use windows::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR,
        IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY,
    };
    use windows::Win32::System::IO::DeviceIoControl;

    if root.as_bytes().get(1) != Some(&b':') {
        return false;
    }
    let path: Vec<u16> = format!(r"\\.\{}", &root[..2]).encode_utf16().chain([0]).collect();
    let Ok(volume) = nt::open_path(&path, 0, 0) else {
        return false;
    };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut bytes = 0;
    // SAFETY: in and out structures are locals passed with their sizes; the call is synchronous.
    let ok = unsafe {
        DeviceIoControl(
            nt::handle(&volume),
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            size_of_val(&query) as u32,
            Some((&raw mut answer).cast()),
            size_of_val(&answer) as u32,
            Some(&mut bytes),
            None,
        )
    };
    ok.is_ok() && answer.IncursSeekPenalty != 0
}

pub(super) fn auto_threads(info: &VolumeInfo, background: bool) -> usize {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    if background {
        (cores / 4).clamp(2, 4)
    } else if info.network {
        16
    } else if seek_penalty(&info.root) {
        4
    } else {
        (cores * 2).min(32)
    }
}

/// Enumerates everything below `info.root`. The cursor of the outcome is `None`.
pub fn walk(
    info: &VolumeInfo,
    opts: &WalkOptions,
    sink: &mut dyn EntrySink,
    progress: &dyn Fn(u64),
    cancel: &CancelToken,
) -> io::Result<ScanOutcome> {
    run(info, opts, Method::default(), sink, progress, cancel, &mut || {})
}

/// Pushes everything below one folder of the volume: for a folder moved in from a place that is not
/// indexed. `path` is its absolute path and `id` its id, which its direct children get as parent.
/// Exclusions apply as in [`walk`]; `opts.skip` sees depths counted from the volume root.
pub fn walk_folder(
    info: &VolumeInfo,
    path: &[u16],
    id: FileId,
    opts: &WalkOptions,
    sink: &mut dyn EntrySink,
    cancel: &CancelToken,
) -> io::Result<ScanOutcome> {
    crate::ntfs::refuse_raised()?;
    let relative = below(&info.root, path)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "folder is not below the root"))?;
    let start = Some((relative, id));
    run_from(info, start, opts, Method::default(), sink, &|_| {}, cancel, &mut || {})
}

/// `path` relative to `root`, with or without a `\\?\` prefix; `None` if it is not inside.
fn below<'a>(root: &str, path: &'a [u16]) -> Option<&'a [u16]> {
    let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let mut root = wide(root);
    let path = if let Some(unc) = path.strip_prefix(wide(r"\\?\UNC\").as_slice()) {
        root.drain(..2.min(root.len()));
        unc
    } else {
        path.strip_prefix(wide(r"\\?\").as_slice()).unwrap_or(path)
    };
    let head = path.get(..root.len())?;
    let rest = path[root.len()..].strip_prefix(&[u16::from(b'\\')])?;
    let end = rest.iter().rposition(|&c| c != u16::from(b'\\'))? + 1;
    (folded(head) == folded(&root)).then(|| &rest[..end])
}

/// `tick` runs on the calling thread every few milliseconds while the walk is under way.
pub(super) fn run(
    info: &VolumeInfo,
    opts: &WalkOptions,
    method: Method,
    sink: &mut dyn EntrySink,
    progress: &dyn Fn(u64),
    cancel: &CancelToken,
    tick: &mut dyn FnMut(),
) -> io::Result<ScanOutcome> {
    run_from(info, None, opts, method, sink, progress, cancel, tick)
}

#[allow(clippy::too_many_arguments)]
fn run_from(
    info: &VolumeInfo,
    start: Option<(&[u16], FileId)>,
    opts: &WalkOptions,
    method: Method,
    sink: &mut dyn EntrySink,
    progress: &dyn Fn(u64),
    cancel: &CancelToken,
    tick: &mut dyn FnMut(),
) -> io::Result<ScanOutcome> {
    let relative = start.map_or(&[][..], |(relative, _)| relative);
    let top_path = nt::verbatim(&info.root, relative);
    let open_top = || {
        let flags = nt::BACKUP_SEMANTICS | nt::OPEN_NO_RECALL;
        nt::open_path(&top_path, nt::LIST_DIRECTORY, flags)
    };
    let filter = Filter::new(opts.exclusions, &info.root);
    let closed = Closed::new(opts.exclusions, &info.root);
    let (mut hash, mut trail, mut depth) = (FNV_SEED, filter.root(), 0);
    let mut kept = closed.root();
    for part in relative.split(|&c| c == u16::from(b'\\')) {
        if part.is_empty() {
            continue;
        }
        let name = folded(part);
        let (excluded, next) = filter.enter(trail, &name);
        if excluded {
            return Ok(ScanOutcome { cursor: None, complete: true, skipped: 0 });
        }
        kept = closed.enter(kept, &name);
        if closed.on && kept.is_none() && smart::closed_by_name(&name) {
            return Ok(ScanOutcome { cursor: None, complete: true, skipped: 0 });
        }
        (hash, trail, depth) = (extend_hash(hash, &name), next, depth + 1);
    }
    let top = Arc::new(open_top()?);
    let threads = match opts.threads {
        0 => auto_threads(info, opts.background),
        n => n,
    };
    let job = Job {
        parent: None,
        name: Box::default(),
        id: start.map_or(info.root_id, |(_, id)| id),
        hash,
        trail,
        kept,
        depth,
        cloud: false,
        #[cfg(test)]
        path: top_path
            .strip_suffix(&[u16::from(b'\\'), 0])
            .or_else(|| top_path.strip_suffix(&[0]))
            .unwrap_or_default()
            .to_vec(),
    };
    let shared = Shared {
        queue: Mutex::new(Queue { outstanding: 1, ..Default::default() }),
        wake: Condvar::new(),
        skipped: AtomicU64::new(0),
        unread: start.map(|_| Mutex::default()),
        failed: AtomicBool::new(false),
        filter,
        closed,
        skip: opts.skip,
        cancel,
        method,
        background: opts.background,
        spare: Mutex::default(),
    };
    let mut count = 0u64;
    std::thread::scope(|scope| -> io::Result<()> {
        let (tx, rx) = bounded::<Batch>(threads.min(IN_FLIGHT));
        let mut first = Some((job, top));
        for i in 0..threads {
            let (tx, shared, top) = (tx.clone(), &shared, first.take());
            let spawned = std::thread::Builder::new()
                .name(format!("walk-{i}"))
                .stack_size(256 * 1024)
                .spawn_scoped(scope, move || shared.work(top, tx));
            if let Err(e) = spawned {
                shared.stop();
                return Err(e);
            }
        }
        drop(tx);
        let (mut reported, mut reported_at) = (0, Instant::now());
        while !cancel.is_cancelled() {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(mut batch) => {
                    for e in &batch.entries {
                        let start = e.start as usize;
                        let is_dir = e.flags & flags::DIR != 0;
                        sink.push(RawEntry {
                            id: e.id,
                            parent: e.parent,
                            name: &batch.names[start..start + usize::from(e.len)],
                            size: (!is_dir).then_some(e.size),
                            modified: nt::unix_time(e.modified),
                            flags: e.flags,
                        });
                    }
                    count += batch.entries.len() as u64;
                    batch.clear();
                    shared.spare.lock().push(batch);
                    if count - reported >= 50_000 || reported_at.elapsed() >= REPORT_EVERY {
                        (reported, reported_at) = (count, Instant::now());
                        progress(count);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            tick();
        }
        Ok(())
    })?;
    progress(count);
    for folder in shared.unread.iter().flat_map(|u| std::mem::take(&mut *u.lock())) {
        sink.unread(folder);
    }
    #[cfg(test)]
    super::tests::PEAK_QUEUE.fetch_max(shared.queue.lock().peak, Relaxed);
    // A drive pulled mid-walk shows up as countless unreadable folders, not as one error.
    let complete = !cancel.is_cancelled() && !shared.failed.load(Relaxed) && open_top().is_ok();
    Ok(ScanOutcome { cursor: None, complete, skipped: shared.skipped.load(Relaxed) })
}
