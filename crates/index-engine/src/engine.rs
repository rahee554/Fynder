//! The engine: one worker thread per volume keeps its state current; searches read all of them.
use crate::base::{self, unpack_size, unpack_time, Meta};
use crate::builder::Collector;
use crate::persist::Store;
use crate::provider::{
    Change, Cursor, EngineConfig, EntrySink, Interrupter, PollOutcome, Provider, ScanOutcome, VolumeInfo,
};
use crate::rescan::{Compare, Scanned, APPLY_BATCH};
use crate::rules::{self, Rules};
use crate::search::{self, Ranked, SearchOptions, Target};
use crate::smart::{self, Census};
use crate::state::State;
use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use parking_lot::{Mutex, RwLock, RwLockReadGuard};
use search_core::cancel::CancelSource;
use search_core::{text, CancelToken, Hit, Query, RecordRef, Scope, StableId};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Longest wait for changes before the worker looks at its housekeeping.
const POLL: Duration = Duration::from_secs(30);
/// The most that a delta may hold is a tenth of the volume, within these limits: more is compacted,
/// and a comparing scan that finds more becomes a full build at once. An entry takes about 150
/// bytes, so the upper limit keeps a drive below 15 MB while a build changes many files. Deleted
/// records cost one bit each and weigh little.
const COMPACT_MIN: usize = if cfg!(test) { 500 } else { 50_000 };
const COMPACT_MAX: usize = if cfg!(test) { 1_000 } else { 100_000 };
/// Save the delta when the journal has moved this many bytes (it holds 32 MB by default).
const SAVE_DISTANCE: i64 = 4 << 20;
/// Without a journal: save the delta when this much has been added to it.
const SAVE_PILE: usize = if cfg!(test) { 100 } else { 10_000 };
/// A share that keeps losing changes is rescanned after this wait, doubled each time up to the
/// maximum. The first loss after a quiet period is rescanned at once.
const BACKOFF: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 30_000 });
const BACKOFF_MAX: Duration = Duration::from_secs(600);
/// Time between two looks at a volume that lost changes and waits for its rescan.
const LOST_PAUSE: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq)]
pub enum VolumeState {
    /// Waiting for its worker.
    Starting,
    /// First scan or rescan; an older index keeps answering meanwhile.
    Scanning,
    Ready,
    Paused,
    Offline,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct VolumeStatus {
    pub slot: u16,
    pub info: VolumeInfo,
    pub state: VolumeState,
    /// Searchable records.
    pub records: usize,
    /// Entries read by the running scan.
    pub scanned: u64,
    /// Folders the last scan could not read.
    pub skipped: u64,
    /// Duration of the last full scan in this session, including the build.
    pub last_scan: Option<Duration>,
    /// Snapshot size on disk.
    pub file_bytes: u64,
    /// The running scan only checks an index that is searchable meanwhile.
    pub checking: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// `status()` of this volume changed.
    Status(u16),
    /// Records changed: an open result list may be stale.
    Changed(u16),
}

/// What happened to the scope of a query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScopeStatus {
    #[default]
    Ok,
    /// The drive or folder is not part of the index. Nothing was searched.
    NotIndexed,
    /// At least one volume in scope has no index yet: results are incomplete.
    Incomplete,
}

/// Why something is not in the index, see [`Engine::missing`]. The paths are those of the folder that is
/// the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    /// Its drive or folder is not searched at all.
    Drive,
    /// The first scan is not done.
    NotYet,
    /// The user or the default list leaves this out.
    LeftOut(String),
    /// Only the name of this folder is indexed, for example `node_modules`.
    Closed(String),
    /// Nothing speaks against it: the index does not know it yet.
    Unread,
}

#[derive(Clone, Debug, Default)]
pub struct SearchResults {
    pub hits: Vec<Ranked>,
    /// Number of matches, of which `hits` holds the best.
    pub total: usize,
    pub scope: ScopeStatus,
    /// Nothing matched; `hits` only have similar names (`SearchOptions::loose`).
    pub loose: bool,
    /// Hidden items have the words as well, but were not asked for (`Hidden::None`).
    pub has_hidden: bool,
    /// Slots of the volumes that were read.
    pub touched: Vec<u16>,
    pub elapsed: Duration,
}

/// A one-off replacement for the provider's own scan, e.g. the elevated MFT scan.
pub type ScanFn =
    Box<dyn FnOnce(&mut dyn EntrySink, &dyn Fn(u64), &CancelToken) -> io::Result<ScanOutcome> + Send>;

enum Command {
    Rebuild,
    Check,
    /// Compares again, or only what is in the folder at this path.
    Reread(Option<String>),
    ScanWith(ScanFn),
    Pause,
    Resume,
    Rules(Rules),
    Stop,
}

struct Volume {
    slot: u16,
    info: VolumeInfo,
    /// Changed by the worker only, which also keeps the other pointer while it compares a scan.
    state: RwLock<Option<Arc<State>>>,
    status: Mutex<VolumeStatus>,
    scanned: AtomicU64,
    commands: Sender<Command>,
    /// Interrupts the worker's current wait or scan.
    interrupt: CancelSource,
    interrupter: Interrupter,
    /// Held while a command is sent and interrupts, and while the worker takes a token: a token
    /// taken after a command was sent is never cancelled by that command.
    gate: Mutex<()>,
    /// Hash of the rules last sent to the worker.
    rules: AtomicU64,
    #[cfg(test)]
    pub(crate) send_stall_ms: AtomicU64,
}

impl Volume {
    fn send(&self, c: Command) {
        let _gate = self.gate.lock();
        let interrupts = match c {
            // Nothing has to stop for a resume: a scan that is running goes on.
            Command::Resume => false,
            // Nor for a check: the running scan is one.
            Command::Check | Command::Reread(_) => self.status.lock().state != VolumeState::Scanning,
            _ => true,
        };
        let _ = self.commands.send(c);
        #[cfg(test)]
        std::thread::sleep(Duration::from_millis(self.send_stall_ms.load(Relaxed)));
        if interrupts {
            self.interrupt.next();
            self.interrupter.fire();
        }
    }
}

type OnEvent = Arc<dyn Fn(EngineEvent) + Send + Sync>;

pub struct Engine {
    volumes: RwLock<Vec<Arc<Volume>>>,
    workers: Mutex<Vec<(u16, JoinHandle<()>)>>,
    config: Mutex<EngineConfig>,
    pool: rayon::ThreadPool,
    on_event: OnEvent,
    generations: Arc<AtomicU32>,
    slots: AtomicU32,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Engine {
    /// `on_event` is called from worker threads and must return quickly.
    pub fn new(
        config: EngineConfig,
        on_event: impl Fn(EngineEvent) + Send + Sync + 'static,
    ) -> io::Result<Engine> {
        let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
        let threads = if config.search_threads > 0 { config.search_threads } else { (cpus / 2).clamp(2, 8) };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("search-{i}"))
            .build()
            .map_err(io::Error::other)?;
        std::fs::create_dir_all(&config.data_dir)?;
        Ok(Engine {
            volumes: RwLock::default(),
            workers: Mutex::default(),
            config: Mutex::new(config),
            pool,
            on_event: Arc::new(on_event),
            // Not zero, so that a made-up reference never resolves.
            generations: Arc::new(AtomicU32::new(1)),
            slots: AtomicU32::new(0),
        })
    }

    fn rules(&self, info: &VolumeInfo) -> Rules {
        let c = self.config.lock();
        Rules::new(&info.root, &c.exclusions, &c.high_priority, &c.low_priority)
    }

    /// Starts indexing a volume and returns its slot. A saved index is searchable at once.
    pub fn add_volume(&self, provider: Box<dyn Provider>) -> io::Result<u16> {
        let info = provider.info().clone();
        let slot = self.slots.fetch_add(1, Relaxed) as u16;
        let store = Store::new(&self.config.lock().data_dir, info.key)?;
        let (commands, inbox) = unbounded();
        let rules = self.rules(&info);
        let volume = Arc::new(Volume {
            slot,
            state: RwLock::new(None),
            status: Mutex::new(VolumeStatus {
                slot,
                info: info.clone(),
                state: VolumeState::Starting,
                records: 0,
                scanned: 0,
                skipped: 0,
                last_scan: None,
                file_bytes: 0,
                checking: false,
            }),
            scanned: AtomicU64::new(0),
            commands,
            interrupt: CancelSource::default(),
            interrupter: Interrupter::default(),
            gate: Mutex::new(()),
            rules: AtomicU64::new(rules.hash),
            #[cfg(test)]
            send_stall_ms: AtomicU64::new(0),
            info: info.clone(),
        });
        let worker = Worker {
            volume: volume.clone(),
            provider,
            store,
            rules,
            inbox,
            on_event: self.on_event.clone(),
            generations: self.generations.clone(),
            seq: 0,
            next_seq: 1,
            cursor: None,
            saved: None,
            dirty: false,
            saved_size: 0,
            due: false,
            outdated: false,
            full: false,
            checking: false,
            loaded: false,
            scanned: false,
            replacement: None,
            reread: Vec::new(),
            stopped: false,
            rescan_at: None,
            backoff: Duration::ZERO,
            scanned_at: None,
        };
        self.volumes.write().push(volume);
        let thread =
            std::thread::Builder::new().name(format!("index-{}", info.root)).spawn(move || worker.run())?;
        self.workers.lock().push((slot, thread));
        Ok(slot)
    }

    /// Stops indexing a volume. `forget` also deletes its files.
    pub fn remove_volume(&self, slot: u16, forget: bool) {
        let Some(v) = self.volume(slot) else { return };
        self.volumes.write().retain(|v| v.slot != slot);
        v.send(Command::Stop);
        let mut workers = self.workers.lock();
        if let Some(i) = workers.iter().position(|w| w.0 == slot) {
            let _ = workers.swap_remove(i).1.join();
        }
        if forget {
            *v.state.write() = None;
            if let Ok(store) = Store::new(&self.config.lock().data_dir, v.info.key) {
                store.remove_all();
            }
        }
    }

    /// Deletes the index files of a volume that is not in use here, left from an earlier start.
    pub fn forget(&self, key: u64) {
        if self.volumes.read().iter().any(|v| v.info.key == key) {
            return;
        }
        if let Ok(store) = Store::new(&self.config.lock().data_dir, key) {
            store.remove_all();
        }
    }

    #[cfg(test)]
    pub(crate) fn stall_sends(&self, slot: u16, ms: u64) {
        if let Some(v) = self.volume(slot) {
            v.send_stall_ms.store(ms, Relaxed);
        }
    }

    fn volume(&self, slot: u16) -> Option<Arc<Volume>> {
        self.volumes.read().iter().find(|v| v.slot == slot).cloned()
    }
    fn command(&self, slot: u16, c: Command) {
        if let Some(v) = self.volume(slot) {
            v.send(c);
        }
    }
    pub fn rebuild(&self, slot: u16) {
        self.command(slot, Command::Rebuild);
    }
    /// Compares the index with the drive once and takes over what is different. It stays usable.
    pub fn check(&self, slot: u16) {
        self.command(slot, Command::Check);
    }
    /// Reads what is in this folder from the disk again, or the whole drive at its root. What the index
    /// has stays searchable. False: the path is not indexed, or that is paused.
    pub fn reread(&self, path: &str) -> bool {
        let volumes = self.volumes.read().clone();
        let Some((volume, comps)) = owner(&volumes, path) else { return false };
        if volume.status.lock().state == VolumeState::Paused {
            return false;
        }
        volume.send(Command::Reread((!comps.is_empty()).then(|| path.to_string())));
        true
    }
    pub fn pause(&self, slot: u16) {
        self.command(slot, Command::Pause);
    }
    pub fn resume(&self, slot: u16) {
        self.command(slot, Command::Resume);
    }
    /// Rebuilds from another source. If it fails, the volume's own scan is not started: the previous
    /// index stays and the status says why. If it is interrupted, it can not run again, so the
    /// volume's own scan takes its place.
    pub fn scan_with(&self, slot: u16, scan: ScanFn) {
        self.command(slot, Command::ScanWith(scan));
    }

    /// Applies new exclusions and priorities; affected volumes are rescanned.
    pub fn configure(&self, change: impl FnOnce(&mut EngineConfig)) {
        change(&mut self.config.lock());
        for v in self.volumes.read().iter() {
            let rules = self.rules(&v.info);
            if v.rules.swap(rules.hash, Relaxed) != rules.hash {
                v.send(Command::Rules(rules));
            }
        }
    }

    pub fn status(&self) -> Vec<VolumeStatus> {
        let read = |v: &Arc<Volume>| {
            let mut s = v.status.lock().clone();
            s.scanned = v.scanned.load(Relaxed);
            s
        };
        self.volumes.read().iter().map(read).collect()
    }

    /// Saves pending changes and stops all workers.
    pub fn shutdown(&self) {
        for v in self.volumes.read().iter() {
            v.send(Command::Stop);
        }
        for (_, w) in self.workers.lock().drain(..) {
            let _ = w.join();
        }
    }

    // ---- searching ----------------------------------------------------------------------------

    pub fn search(&self, query: &Query, opts: &SearchOptions, cancel: &CancelToken) -> SearchResults {
        let started = Instant::now();
        let volumes = self.volumes.read().clone();
        let mut out = SearchResults::default();
        let picked = select(&volumes, query);
        if picked.is_empty() {
            out.scope = ScopeStatus::NotIndexed;
            return out;
        }
        let guards: Vec<_> = picked.iter().map(|(v, folders)| (v.slot, v.state.read(), folders)).collect();
        let mut targets = Vec::new();
        for (slot, guard, folders) in &guards {
            let Some(state) = guard.as_ref() else {
                out.scope = ScopeStatus::Incomplete;
                continue;
            };
            let view = state.base.view();
            let dirs: Vec<u32> = folders.iter().filter_map(|f| state.lookup(&view, f)).collect();
            if !dirs.is_empty() {
                // One folder that the user is in, not those of a custom filter.
                let near = (query.scope != Scope::Global && query.within.is_empty()).then(|| dirs[0]);
                targets.push(Target { slot: *slot, state, dirs, near });
            }
        }
        if targets.is_empty() {
            if out.scope == ScopeStatus::Ok {
                out.scope = ScopeStatus::NotIndexed;
            }
            return out;
        }
        out.touched = targets.iter().map(|t| t.slot).collect();
        let found = self.pool.install(|| search::run(&targets, query, opts, cancel));
        (out.hits, out.total) = (found.hits, found.total);
        (out.loose, out.has_hidden) = (found.loose, found.has_hidden);
        out.elapsed = started.elapsed();
        out
    }

    /// Reads a record for display. `None` when it is gone or the index was rebuilt since.
    pub fn resolve(&self, r: RecordRef) -> Option<Hit> {
        let volume = self.volume(r.slot)?;
        let guard = volume.state.read();
        let st = guard.as_ref().filter(|s| s.generation == r.generation)?;
        let v = st.base.view();
        if st.current(r.index) != Some(r.index) {
            return None;
        }
        Some(hit(st, &v, r, st.rel_path(&v, r.index)?))
    }

    pub fn resolve_all(&self, hits: &[Ranked]) -> Vec<Hit> {
        let scored = |r: &Ranked| self.resolve(r.record).map(|h| Hit { score: r.score, ..h });
        hits.iter().filter_map(scored).collect()
    }

    /// The record for an absolute path, if it is indexed.
    pub fn lookup(&self, path: &str) -> Option<Hit> {
        self.with_folder(path, |slot, st, node| {
            let v = st.base.view();
            let index = st.current(node)?;
            let r = RecordRef { generation: st.generation, slot, index };
            Some(hit(st, &v, r, st.rel_path(&v, index)?))
        })
        .flatten()
    }

    /// Why this path, which exists, is not in the index. `None`: it is.
    pub fn missing(&self, path: &str) -> Option<Missing> {
        let volumes = self.volumes.read().clone();
        let Some((volume, comps)) = owner(&volumes, path) else { return Some(Missing::Drive) };
        let guard = volume.state.read();
        let Some(st) = guard.as_ref() else { return Some(Missing::NotYet) };
        let v = st.base.view();
        let names: Vec<&str> = path.split(['\\', '/']).filter(|c| !c.is_empty()).collect();
        // The path as it was typed, down to the component `n` below the root.
        let upto = |n: usize| names[..names.len() - (comps.len() - n).min(names.len())].join("\\");
        let mut dir = 0;
        for n in 1..=comps.len() {
            match st.lookup(&v, &comps[..n]) {
                Some(node) => dir = node,
                None => {
                    let comp = &comps[n - 1];
                    let excluded = st.rules.for_path(&comps[..n]) == Some(rules::PathRule::Exclude);
                    if excluded || st.rules.excludes_name(comp) {
                        return Some(Missing::LeftOut(upto(n)));
                    }
                    let around = st.meta(&v, st.current(dir)?).flags;
                    if around & search_core::flags::CLOSED != 0 {
                        return Some(Missing::Closed(upto(n - 1)));
                    }
                    let last = n == comps.len();
                    if last && st.rules.leaves_out(comp, around & search_core::flags::PACKAGE != 0) {
                        return Some(Missing::Closed(upto(n - 1)));
                    }
                    return Some(Missing::Unread);
                }
            }
        }
        None
    }

    /// The record with this id, wherever it was moved to or whatever letter its drive has now.
    pub fn lookup_id(&self, id: StableId) -> Option<Hit> {
        let volumes = self.volumes.read().clone();
        let volume = volumes.iter().find(|v| v.info.key == id.volume)?;
        let guard = volume.state.read();
        let st = guard.as_ref()?;
        let v = st.base.view();
        let index = st.current(st.node_by_id(&v, id.file)?)?;
        let r = RecordRef { generation: st.generation, slot: volume.slot, index };
        Some(hit(st, &v, r, st.rel_path(&v, index)?))
    }

    /// Every file whose size is one of `sizes`, wherever it is.
    pub fn files_of_size(&self, sizes: &HashSet<u64>, cancel: &CancelToken) -> Vec<Hit> {
        let volumes = self.volumes.read().clone();
        let mut out = Vec::new();
        for volume in volumes {
            let guard = volume.state.read();
            let Some(st) = guard.as_ref() else { continue };
            let v = st.base.view();
            for (i, index) in st.live_nodes().enumerate() {
                if i % 65_536 == 0 && cancel.is_cancelled() {
                    return Vec::new();
                }
                let m = st.meta(&v, index);
                let wanted = m.flags & search_core::flags::DIR == 0
                    && unpack_size(m.size).is_some_and(|size| sizes.contains(&size));
                if let Some(rel) = wanted.then(|| st.rel_path(&v, index)).flatten() {
                    let r = RecordRef { generation: st.generation, slot: volume.slot, index };
                    out.push(hit(st, &v, r, rel));
                }
            }
        }
        out
    }

    /// Direct children of an indexed folder, folders first, by name; at most `limit`.
    pub fn list_folder(&self, path: &str, limit: usize) -> Vec<Hit> {
        self.with_folder(path, |slot, st, node| {
            let v = st.base.view();
            let mut nodes = st.children(&v, node);
            nodes.sort_by_cached_key(|&n| {
                let is_dir = st.meta(&v, n).flags & search_core::flags::DIR != 0;
                (!is_dir, st.folded(&v, n).to_vec())
            });
            nodes.truncate(limit);
            let to_hit = |index: u32| {
                let r = RecordRef { generation: st.generation, slot, index };
                Some(hit(st, &v, r, st.rel_path(&v, index)?))
            };
            nodes.into_iter().filter_map(to_hit).collect()
        })
        .unwrap_or_default()
    }

    fn with_folder<R>(&self, path: &str, f: impl FnOnce(u16, &State, u32) -> R) -> Option<R> {
        let volumes = self.volumes.read().clone();
        let (volume, comps) = owner(&volumes, path)?;
        let guard: RwLockReadGuard<_> = volume.state.read();
        let st = guard.as_ref()?;
        let node = st.lookup(&st.base.view(), &comps)?;
        Some(f(volume.slot, st, node))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn hit(st: &State, v: &base::View, record: RecordRef, (rel, name_at): (Vec<u8>, usize)) -> Hit {
    let m = st.meta(v, record.index);
    let mut path = st.info.root.clone();
    let mut path_wide: Vec<u16> = path.encode_utf16().collect();
    // The two parts are converted on their own so that `name_start` is right after replacements.
    path.push_str(&String::from_utf8_lossy(&rel[..name_at]));
    let name_start = path.len();
    path.push_str(&String::from_utf8_lossy(&rel[name_at..]));
    text::wtf8_to_wide(&rel, &mut path_wide);
    let hidden = m.flags & (search_core::flags::HIDDEN | search_core::flags::SYSTEM) != 0 || {
        let above = st.chain(v, record.index).unwrap_or_default();
        above.iter().skip(1).any(|&n| st.meta(v, n).flags & search_core::flags::HIDDEN != 0)
    };
    if rel.is_empty() {
        path.push('\\');
        path_wide.push(b'\\' as u16);
    }
    Hit {
        record,
        id: StableId { volume: st.info.key, file: st.id(v, record.index) },
        path,
        path_wide,
        name_start,
        flags: m.flags,
        // The root of a drive is marked as a system folder.
        hidden: hidden && !rel.is_empty(),
        size: unpack_size(m.size),
        modified: unpack_time(m.modified),
        score: 0,
    }
}

/// Beside the worker, which has changes to follow. Searches do without the map until it is there.
fn map_names(base: Arc<base::Base>) {
    let _ = std::thread::Builder::new().name("name map".into()).spawn(move || base.map_names());
}

/// The volume that covers `path` most closely, and the components below its root.
fn owner(volumes: &[Arc<Volume>], path: &str) -> Option<(Arc<Volume>, Vec<Vec<u8>>)> {
    let covering = volumes.iter().filter_map(|v| Some((v, rules::components_below(&v.info.root, path)?)));
    covering.max_by_key(|(v, _)| v.info.root.len()).map(|(v, c)| (v.clone(), c))
}

type Folders = Vec<Vec<Vec<u8>>>;

/// Volumes in scope with the folders (components below the root) to search in each. The root itself
/// is an empty component list.
fn select(volumes: &[Arc<Volume>], query: &Query) -> Vec<(Arc<Volume>, Folders)> {
    // Folder restrictions of custom filters, cut down to the scope.
    let scope = match &query.scope {
        Scope::Global => None,
        Scope::Drive(d) => Some(format!("{d}:")),
        Scope::Dir(d) => Some(d.clone()),
    };
    let inside = |outer: &str, inner: &str| rules::components_below(outer, inner).is_some();
    let paths: Option<Vec<String>> = match (scope, query.within.is_empty()) {
        (None, true) => None,
        (None, false) => Some(query.within.clone()),
        (Some(s), true) => Some(vec![s]),
        (Some(s), false) => {
            let cut = |w: &String| {
                if inside(&s, w) {
                    Some(w.clone())
                } else {
                    inside(w, &s).then(|| s.clone())
                }
            };
            Some(query.within.iter().filter_map(cut).collect())
        }
    };
    let Some(paths) = paths else {
        return volumes.iter().map(|v| (v.clone(), vec![Vec::new()])).collect();
    };
    let mut out: Vec<(Arc<Volume>, Folders)> = Vec::new();
    for path in paths {
        let mut found: Vec<(Arc<Volume>, Vec<Vec<u8>>)> = owner(volumes, &path).into_iter().collect();
        if found.is_empty() {
            // Folders that are indexed on their own below the wanted place.
            let below = volumes.iter().filter(|v| inside(&path, &v.info.root));
            found.extend(below.map(|v| (v.clone(), Vec::new())));
        }
        for (v, comps) in found {
            match out.iter_mut().find(|(o, _)| o.slot == v.slot) {
                Some((_, folders)) => folders.push(comps),
                None => out.push((v, vec![comps])),
            }
        }
    }
    out
}

// ---- worker ------------------------------------------------------------------------------------

struct Worker {
    volume: Arc<Volume>,
    provider: Box<dyn Provider>,
    store: Store,
    rules: Rules,
    inbox: Receiver<Command>,
    on_event: OnEvent,
    generations: Arc<AtomicU32>,
    /// Sequence number of the snapshot in use, and of the next one.
    seq: u32,
    next_seq: u32,
    /// Position up to which changes are applied.
    cursor: Option<Cursor>,
    /// Position covered by the files on disk.
    saved: Option<Cursor>,
    /// Changes applied since the files were written.
    dirty: bool,
    /// Size of the delta when it was saved.
    saved_size: usize,
    /// The volume's own scan is wanted and has not succeeded yet.
    due: bool,
    /// The index was built with other rules, before this start: nothing can be compared with it.
    outdated: bool,
    /// A rebuild was asked for: the next scan does not compare with the index.
    full: bool,
    /// The running scan compares with the index.
    checking: bool,
    /// It started with an index from the disk, and whether a scan began since.
    loaded: bool,
    scanned: bool,
    /// A replacement scan that has not started yet. It runs before the volume's own.
    replacement: Option<ScanFn>,
    /// Folders to read again.
    reread: Vec<String>,
    stopped: bool,
    /// When the rescan for lost changes is to run, while it is held back.
    rescan_at: Option<Instant>,
    /// Wait before the next rescan for lost changes.
    backoff: Duration,
    /// End of the last successful scan.
    scanned_at: Option<Instant>,
}

/// What listing a folder brought.
#[derive(Default)]
struct Owned {
    changes: Vec<Change>,
    ids: HashSet<u64>,
    /// Folders that could not be listed: what the index has in them stays.
    unread: HashSet<u64>,
}

impl EntrySink for Owned {
    fn unread(&mut self, folder: u64) {
        self.unread.insert(folder);
    }
    fn push(&mut self, e: crate::provider::RawEntry<'_>) {
        self.ids.insert(e.id);
        if e.flags & search_core::flags::UNLISTED != 0 {
            self.unread.insert(e.id);
        }
        self.changes.push(Change::Upsert(crate::provider::OwnedEntry {
            id: e.id,
            parent: e.parent,
            name: e.name.to_vec(),
            size: e.size,
            modified: e.modified,
            flags: e.flags & !search_core::flags::UNLISTED,
        }));
    }
}

impl Worker {
    fn run(mut self) {
        self.volume.interrupter.install();
        smart::install(self.rules.policy.clone());
        self.load();
        while !self.stopped {
            if self.due || self.replacement.is_some() {
                self.scan();
            } else if let Some(path) = self.reread.pop() {
                self.read_folder(path);
            } else {
                self.poll();
            }
        }
        self.save_delta();
    }

    fn token(&self) -> CancelToken {
        let _gate = self.volume.gate.lock();
        self.volume.interrupt.next()
    }

    fn set(&self, state: VolumeState) {
        let records = self.volume.state.read().as_ref().map_or(0, |s| s.live());
        let bytes = self.volume.state.read().as_ref().map_or(0, |s| s.base.file_len() as u64);
        {
            let mut s = self.volume.status.lock();
            let checking = self.checking;
            if s.state == state && s.records == records && s.file_bytes == bytes && s.checking == checking {
                return;
            }
            (s.state, s.records, s.file_bytes, s.checking) = (state, records, bytes, checking);
        }
        (self.on_event)(EngineEvent::Status(self.volume.slot));
    }

    fn new_state(&self, base: Arc<base::Base>, rules: Rules) -> State {
        let generation = self.generations.fetch_add(1, Relaxed);
        State::new(self.volume.info.clone(), base, rules, generation)
    }

    /// Makes `state` the current one and drops the snapshot it replaces.
    fn publish(&self, state: State) {
        let old = self.volume.state.write().replace(Arc::new(state));
        if let Some(old) = old {
            old.base.retire();
        }
    }

    /// Runs `f` on the state under the write lock.
    fn change<R>(&self, f: impl FnOnce(&mut State) -> R) -> Option<R> {
        self.volume.state.write().as_mut().and_then(Arc::get_mut).map(f)
    }

    /// Opens the saved index. It answers searches before it has been checked or brought up to date.
    fn load(&mut self) {
        let (found, next_seq) = self.store.load();
        self.next_seq = next_seq;
        self.due = true;
        let Some((base, seq)) = found else { return };
        let same_root = base.meta.root_id == self.volume.info.root_id;
        if !same_root {
            drop(base);
            self.store.remove(seq);
            return;
        }
        // Built with other rules, by an older version for example: better than nothing for the hours
        // that a full scan may take. The differing hash makes that scan a full one.
        self.outdated = base.meta.rules != self.rules.hash;
        let mut rules = self.rules.clone();
        rules.hash = base.meta.rules;
        self.seq = seq;
        self.cursor = base.meta.cursor;
        let mut state = self.new_state(Arc::new(base), rules);
        if let Some(cursor) = self.store.load_delta(seq, &mut state) {
            self.cursor = cursor;
        }
        (self.saved, self.saved_size, self.dirty) = (self.cursor, state.delta_size(), false);
        let base = state.base.clone();
        self.publish(state);
        self.set(VolumeState::Ready);
        (self.on_event)(EngineEvent::Changed(self.volume.slot));
        if !base.verify() {
            *self.volume.state.write() = None;
            self.store.remove(seq);
            return;
        }
        // Its pages were just read, so this costs little now.
        map_names(base);
        // Without a persistent change stream nobody knows what happened since the last run.
        self.due = self.outdated || self.cursor.is_none();
        self.loaded = true;
    }

    fn command(&mut self, c: Command) {
        match c {
            Command::Pause => self.pause(),
            c => self.note(c),
        }
    }

    /// Records what a command asks for.
    fn note(&mut self, c: Command) {
        match c {
            Command::Stop => self.stopped = true,
            // The last scan that was asked for wins.
            Command::Rebuild => (self.due, self.full, self.replacement) = (true, true, None),
            // One that is new, or was compared since the start, is right already.
            Command::Check => self.due |= self.loaded && !self.scanned,
            Command::Reread(None) => self.due = true,
            Command::Reread(Some(path)) => {
                self.reread.retain(|p| *p != path);
                self.reread.push(path);
            }
            Command::ScanWith(f) => self.replacement = Some(f),
            Command::Rules(r) => {
                if r.hash != self.rules.hash {
                    smart::install(r.policy.clone());
                    (self.rules, self.due) = (r, true);
                }
            }
            Command::Pause | Command::Resume => {}
        }
    }

    /// Scans that are asked for meanwhile wait for the resume.
    fn pause(&mut self) {
        self.save_delta();
        self.set(VolumeState::Paused);
        while !self.stopped {
            match self.inbox.recv() {
                Ok(Command::Resume) => {
                    // The gap is replayed from the journal; without one a scan is needed.
                    self.due |= self.cursor.is_none();
                    self.set(VolumeState::Ready);
                    return;
                }
                Ok(c) => self.note(c),
                Err(_) => self.stopped = true,
            }
        }
    }

    /// Handles every waiting command; true if there was one.
    fn drain(&mut self) -> bool {
        let mut any = false;
        while !self.stopped {
            let Ok(c) = self.inbox.try_recv() else { break };
            self.command(c);
            any = true;
        }
        any
    }

    fn scan(&mut self) {
        // Commands that are already waiting come first; the scan's token must be newer than them.
        let token = loop {
            let token = self.token();
            if !self.drain() {
                break token;
            }
        };
        if self.stopped {
            return;
        }
        self.scanned = true;
        let started = Instant::now();
        let volume = self.volume.clone();
        volume.scanned.store(0, Relaxed);
        let source = self.replacement.take();
        let own_scan = source.is_none();
        // With a usable index, the volume's own scan only finds what is different.
        let indexed = volume
            .state
            .read()
            .clone()
            .filter(|st| own_scan && !self.full && !self.outdated && st.rules.hash == self.rules.hash);
        self.checking = indexed.is_some();
        self.set(VolumeState::Scanning);
        let progress = |n: u64| {
            volume.scanned.store(n, Relaxed);
            (self.on_event)(EngineEvent::Status(volume.slot));
        };
        if own_scan {
            self.provider.quiet(indexed.is_some());
        }
        let (result, scanned) = match &indexed {
            Some(st) => {
                let mut sink = Compare::new(st, delta_limit(st.live()));
                let result = self.provider.scan(&mut sink, &progress, &token);
                (result, sink.finish())
            }
            None => {
                let mut entries = Collector::default();
                let result = match source {
                    Some(f) => f(&mut entries, &progress, &token),
                    None => self.provider.scan(&mut entries, &progress, &token),
                };
                (result, Scanned::Full(entries))
            }
        };
        drop(indexed);
        self.checking = false;
        let outcome = match result {
            Ok(o) if o.complete => o,
            Ok(_) => return self.after_failed_scan(None, own_scan, &token),
            Err(e) => return self.after_failed_scan(Some(e), own_scan, &token),
        };
        match scanned {
            Scanned::Full(entries) => {
                if let Err(e) = self.write(entries, outcome.cursor) {
                    return self.after_failed_scan(Some(e), own_scan, &token);
                }
                (self.full, self.due) = (false, false);
            }
            Scanned::Diff(diff) => {
                let mut reopened = Vec::new();
                let changed = diff.apply(&volume.state, &mut reopened);
                if changed {
                    let generation = self.generations.fetch_add(1, Relaxed);
                    self.change(|st| st.generation = generation);
                }
                self.dirty |= changed || outcome.cursor != self.saved;
                self.cursor = outcome.cursor;
                // Listing may be cut short by a command, which asks for a scan again.
                self.due = false;
                self.fill_new_folders(reopened);
                self.save_delta();
            }
        }
        (self.rescan_at, self.scanned_at) = (None, Some(Instant::now()));
        {
            let mut s = volume.status.lock();
            (s.last_scan, s.skipped) = (Some(started.elapsed()), outcome.skipped);
        }
        self.set(VolumeState::Ready);
        (self.on_event)(EngineEvent::Changed(volume.slot));
        self.housekeeping();
        self.set(VolumeState::Ready);
    }

    fn after_failed_scan(&mut self, error: Option<io::Error>, own_scan: bool, token: &CancelToken) {
        let indexed = self.volume.state.read().is_some();
        // A replacement can not run again, so the volume's own scan stands in for one that was cut
        // short, or when there is no index at all.
        if !own_scan && (error.is_none() || !indexed) {
            self.due = true;
        }
        if token.is_cancelled() {
            return; // by a command, which is handled next
        }
        let Some(e) = error else {
            if own_scan {
                // The index there is goes on answering until the next try. A volume that is gone
                // fails that one with an error of its own.
                self.set(if indexed { VolumeState::Ready } else { VolumeState::Offline });
                self.wait(Duration::from_secs(30));
            }
            return;
        };
        let gone = matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotConnected);
        self.set(if gone { VolumeState::Offline } else { VolumeState::Failed(e.to_string()) });
        if own_scan {
            // Try again later, or as soon as someone asks for it.
            self.wait(Duration::from_secs(if gone { 30 } else { 300 }));
        }
    }

    /// Writes a snapshot and makes it the current state.
    fn write(&mut self, entries: Collector, cursor: Option<Cursor>) -> io::Result<()> {
        let seq = self.next_seq;
        let meta = Meta {
            key: self.volume.info.key,
            root_id: self.volume.info.root_id,
            cursor,
            built: now(),
            rules: self.rules.hash,
        };
        let path = self.store.snapshot_path(seq);
        // Left over from a snapshot that is gone.
        self.store.remove_delta(seq);
        let base =
            entries.write(&path, &meta, &self.rules, self.volume.info.is_drive()).inspect_err(|_| {
                let _ = std::fs::remove_file(&path);
            })?;
        let state = self.new_state(Arc::new(base), self.rules.clone());
        let base = state.base.clone();
        self.publish(state);
        // The pages are still warm from writing it.
        map_names(base);
        self.store.remove_delta(self.seq);
        (self.seq, self.next_seq) = (seq, seq.wrapping_add(1).max(1));
        (self.cursor, self.saved, self.saved_size, self.dirty) = (cursor, cursor, 0, false);
        self.outdated = false;
        Ok(())
    }

    fn apply(&mut self, changes: Vec<Change>) {
        let mut new_dirs = Vec::new();
        let mut changes = changes.into_iter().peekable();
        while changes.peek().is_some() {
            let batch = self.change(|st| {
                changes.by_ref().take(APPLY_BATCH).for_each(|c| st.apply(c, &mut new_dirs));
            });
            if batch.is_none() {
                return;
            }
        }
        self.fill_new_folders(new_dirs);
    }

    /// Compares what the index has below a folder with the disk.
    fn read_folder(&mut self, path: String) {
        // As for a scan: what is waiting comes first, and the token must be newer.
        let token = loop {
            let token = self.token();
            if !self.drain() {
                break token;
            }
        };
        if self.stopped {
            return;
        }
        let known = {
            let guard = self.volume.state.read();
            guard.as_ref().and_then(|st| {
                let v = st.base.view();
                let dir = st.lookup(&v, &rules::components_below(&st.info.root, &path)?)?;
                let node = st.current(dir)?;
                let r = RecordRef { generation: st.generation, slot: self.volume.slot, index: node };
                let h = hit(st, &v, r, st.rel_path(&v, node)?);
                let closed = st.meta(&v, node).flags & search_core::flags::CLOSED != 0;
                (h.is_dir() && !closed).then_some((dir, h.path_wide, h.id.file))
            })
        };
        if let Some((dir, wide, id)) = known {
            let mut found = Owned::default();
            let read = self.provider.scan_folder(&wide, id, &mut found, &token);
            if token.is_cancelled() {
                // Another command came: this one is not forgotten.
                self.reread.retain(|p| *p != path);
                self.reread.push(path);
                return;
            }
            // Cut short, or not there: nothing is taken away for that.
            if read.is_ok() && !found.unread.contains(&id) {
                self.change(|st| st.forget_below(dir, &found.ids, &found.unread));
                self.add_found(found.changes);
                self.dirty = true;
                self.housekeeping();
                self.set(VolumeState::Ready);
            }
        }
        (self.on_event)(EngineEvent::Changed(self.volume.slot));
    }

    /// Entries of folders that were read to the end.
    fn add_found(&mut self, found: Vec<Change>) {
        for batch in found.chunks(APPLY_BATCH) {
            self.change(|st| batch.iter().cloned().for_each(|c| st.apply(c, &mut Vec::new())));
        }
        if self.rules.smart() {
            self.find_packages(&found);
        }
    }

    /// A folder that the index did not know may have come with content: list it.
    fn fill_new_folders(&mut self, dirs: Vec<u32>) {
        let token = self.token();
        for node in dirs {
            let known = {
                let guard = self.volume.state.read();
                guard.as_ref().and_then(|st| {
                    let v = st.base.view();
                    let node = st.current(node)?;
                    let r = RecordRef { generation: st.generation, slot: self.volume.slot, index: node };
                    let h = hit(st, &v, r, st.rel_path(&v, node)?);
                    let closed = st.meta(&v, node).flags & search_core::flags::CLOSED != 0;
                    (!closed && !st.has_children(&v, node)).then_some((h.path_wide, h.id.file))
                })
            };
            let Some((path, id)) = known else { continue };
            let mut found = Owned::default();
            // The folder may be gone again; whatever was read is still right.
            let _ = self.provider.scan_folder(&path, id, &mut found, &token);
            if token.is_cancelled() {
                // A command cut it short: only a scan finds the rest. Without a cursor, so that
                // a quit before that scan leads to one at the next start.
                (self.due, self.cursor) = (true, None);
            }
            // `scan_folder` is recursive, so new folders among these need no further look.
            self.add_found(found.changes);
        }
    }

    /// A folder that was listed may be a program package, or hold some.
    fn find_packages(&mut self, found: &[Change]) {
        let mut folders: HashMap<u64, Census> = HashMap::new();
        for c in found {
            if let Change::Upsert(e) = c {
                if e.flags & search_core::flags::DIR == 0 {
                    let mut name = Vec::new();
                    text::wide_to_wtf8(&e.name, &mut name);
                    folders.entry(e.parent).or_default().add(&name);
                }
            }
        }
        for (id, _) in folders.into_iter().filter(|(_, c)| c.is_package()) {
            self.change(|st| st.package_folder(id));
        }
    }

    fn poll(&mut self) {
        let token = self.token();
        self.drain();
        let waiting = self.due || self.replacement.is_some() || !self.reread.is_empty();
        if self.stopped || waiting || token.is_cancelled() {
            return;
        }
        let mut timeout = POLL;
        if let Some(at) = self.rescan_at {
            let left = at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                (self.rescan_at, self.due) = (None, true);
                return;
            }
            timeout = timeout.min(left);
        }
        let mut cursor = self.cursor.unwrap_or_default();
        let mut changes = Vec::new();
        match self.provider.poll(&mut cursor, &mut changes, timeout, &token) {
            Ok(PollOutcome::Ok) => {
                if self.cursor.is_some() {
                    self.cursor = Some(cursor);
                }
                if !changes.is_empty() {
                    self.apply(changes);
                    self.dirty = true;
                    self.housekeeping();
                    self.set(VolumeState::Ready);
                    (self.on_event)(EngineEvent::Changed(self.volume.slot));
                } else if !token.is_cancelled() {
                    // Working again after being offline or failing.
                    self.set(VolumeState::Ready);
                }
            }
            Ok(PollOutcome::Lost) => match self.rescan_at {
                // Already held back. Some sources keep saying so until the rescan, others deliver
                // changes again, so ask at a slow pace.
                Some(at) => self.wait(at.saturating_duration_since(Instant::now()).min(LOST_PAUSE)),
                None => self.lost(),
            },
            Ok(PollOutcome::Offline) => {
                self.set(VolumeState::Offline);
                self.wait(Duration::from_secs(10));
            }
            Err(e) => {
                self.set(VolumeState::Failed(e.to_string()));
                self.wait(Duration::from_secs(60));
            }
        }
    }

    /// Schedules the rescan for lost changes.
    fn lost(&mut self) {
        if self.scanned_at.is_none_or(|t| t.elapsed() > QUIET) {
            self.backoff = Duration::ZERO;
        }
        if self.backoff.is_zero() {
            self.due = true;
        } else {
            self.rescan_at = Some(Instant::now() + self.backoff);
        }
        self.backoff = (self.backoff * 2).clamp(BACKOFF, BACKOFF_MAX);
    }

    /// Sleeps until a command arrives, at most `time`.
    fn wait(&mut self, time: Duration) {
        match self.inbox.recv_timeout(time) {
            Ok(c) => self.command(c),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => self.stopped = true,
        }
    }

    fn housekeeping(&mut self) {
        let Some(st) = self.volume.state.read().clone() else { return };
        let heavy = st.slots.len() + st.patches.len() + st.dead_count / 8;
        if heavy > delta_limit(st.live()) {
            let mut entries = Collector::default();
            st.export(&mut entries);
            drop(st);
            // On failure the delta simply keeps growing until the next attempt.
            let _ = self.write(entries, self.cursor);
            return;
        }
        let far = match (self.cursor, self.saved) {
            (Some(c), Some(s)) => c.next.saturating_sub(s.next) > SAVE_DISTANCE,
            _ => st.delta_size() >= self.saved_size + SAVE_PILE,
        };
        drop(st);
        if far {
            self.save_delta();
        }
    }

    fn save_delta(&mut self) {
        if !self.dirty {
            return;
        }
        let Some(st) = self.volume.state.read().clone() else { return };
        if self.store.save_delta(self.seq, self.cursor, &st).is_ok() {
            (self.saved, self.saved_size, self.dirty) = (self.cursor, st.delta_size(), false);
        }
    }
}

/// See [`COMPACT_MIN`].
fn delta_limit(records: usize) -> usize {
    (records / 10).clamp(COMPACT_MIN, COMPACT_MAX)
}

/// Default folder for index files below a per-user data folder.
pub fn index_dir(data: &std::path::Path) -> PathBuf {
    data.join("index")
}
