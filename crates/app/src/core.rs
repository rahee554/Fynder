//! State shared by all threads: engine, settings, history, applications and mounted volumes.
use index_engine::{index_dir, Engine, EngineEvent, VolumeState, VolumeStatus};
use index_engine::{EngineConfig, Exclusions, VolumeInfo};
use launcher_core::baskets::Baskets;
use launcher_core::history::{self, History};
use launcher_core::settings::{PersonalFolders, Settings, VolumeSetting};
use launcher_core::visited;
use launcher_core::LoadNote;
use parking_lot::{Mutex, RwLock};
use search_core::matcher::{self, Needle};
use search_core::usage::UsageEntry;
use search_core::{pinyin, text, Hit, StableId};
use std::collections::HashMap;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant};
use windows_platform::events::RawHwnd;
use windows_platform::explorer::ExplorerService;
use windows_platform::fs;
use windows_platform::input::{window, Controller};
use windows_platform::ntfs::elevated::{self, Session};
use windows_platform::shell::apps::{self, AppEntry};
use windows_platform::shell::batch::Change;
use windows_platform::shell::icons::{IconCache, IconKey};
use windows_platform::shell::recent;
use windows_platform::sys::{self, KnownFolder};

use crate::format;
use crate::item::{app_id, Item};
use crate::places;
use crate::transfer::Done;
use crate::update::Updates;
use crate::volumes;

/// Something the windows may want to redraw for. Sent from worker threads.
#[derive(Clone, Debug)]
pub enum Notice {
    /// Index state of some volume.
    Status,
    /// Files were created, renamed or removed.
    Changed,
    Icon(IconKey),
    /// The list of drives and folders.
    Volumes,
    /// Something about a new version.
    Update,
}

pub struct App {
    pub entry: Arc<AppEntry>,
    pub id: StableId,
    pub folded: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Mounted {
    pub info: VolumeInfo,
    /// `None`: known but not indexed.
    pub slot: Option<u16>,
    /// Added by the user as a folder rather than found as a drive.
    pub extra: bool,
}

/// One line about the index for footers and the tray.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub busy: bool,
    pub paused: bool,
    pub warning: bool,
    pub text: String,
    /// 0..1, or negative when unknown.
    pub progress: f32,
}

/// The front Explorer window with its title, which changes when it goes to another folder.
#[derive(Default)]
struct Visit {
    window: Option<(RawHwnd, String)>,
    noted: bool,
}

pub struct Core {
    pub data: PathBuf,
    pub engine: Engine,
    pub explorer: ExplorerService,
    pub icons: IconCache,
    pub updates: Updates,
    /// Set once the input thread runs. Absent in tests.
    pub input: OnceLock<Controller>,
    settings: RwLock<Arc<Settings>>,
    save_lock: Mutex<()>,
    /// Changed settings that are not written yet.
    settings_dirty: AtomicBool,
    /// Held while changed settings are applied to the index.
    apply_lock: Mutex<()>,
    history: Mutex<History>,
    history_dirty: AtomicBool,
    apps: RwLock<Arc<Vec<App>>>,
    /// Held while drives are opened and closed, so only [`Core::sync_volumes`] and background jobs
    /// lock it. Everybody else reads `volumes`.
    mounted: Mutex<Vec<Mounted>>,
    /// Held from the look at the disks to the end of its consequences, so that an older look never
    /// replaces a newer one.
    syncing: Mutex<()>,
    /// A thread looks for new drives.
    looking: AtomicBool,
    volumes: RwLock<Vec<Mounted>>,
    /// False when the stored settings could not be read: they must not be overwritten.
    may_save: bool,
    /// What went wrong with the settings at the start.
    start_problem: Option<&'static str>,
    history_told: AtomicBool,
    notify: Arc<dyn Fn(Notice) + Send + Sync>,
    stopping: AtomicBool,
    /// File operations of the user that run, see [`Core::run_user_job`].
    user_jobs: AtomicUsize,
    /// The last copies, moves and new names, for Ctrl+Z. Only as long as Fynder runs.
    pub done: Mutex<Vec<Done>>,
    /// Items collected in several searches. Only as long as Fynder runs.
    baskets: Mutex<Baskets>,
    baskets_dirty: AtomicBool,
    baskets_told: AtomicBool,
}

/// Counts a job of the user for as long as it lives.
struct UserJob(Arc<Core>);

impl Drop for UserJob {
    fn drop(&mut self) {
        self.0.user_jobs.fetch_sub(1, Relaxed);
    }
}

fn engine_exclusions(s: &Settings) -> Exclusions {
    Exclusions {
        paths: s.index.exclusions.paths.clone(),
        names: s.index.exclusions.names.clone(),
        smart: s.index.smart_folders,
    }
}

/// The user's own folders rank higher than the rest of the disk. Downloads is where the user's
/// Downloads folder is, also when it was moved; the profile folder is only the fallback.
fn priority_folders(s: &Settings) -> Vec<String> {
    let mut out = s.index.priority_folders.clone();
    out.extend(sys::desktop_folder());
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    out.extend(
        sys::known_folder(KnownFolder::Downloads)
            .or_else(|| home.as_ref().map(|h| h.join("Downloads").to_string_lossy().into_owned())),
    );
    if let Some(home) = &home {
        for name in ["Desktop", "Documents"] {
            out.push(home.join(name).to_string_lossy().into_owned());
        }
    }
    out
}

/// The personal folders the user keeps indexed, as Windows knows them now.
fn personal_wanted(settings: &Settings) -> Vec<String> {
    personal_kinds(&settings.index.personal_folders).into_iter().filter_map(sys::known_folder).collect()
}

fn personal_kinds(p: &PersonalFolders) -> Vec<KnownFolder> {
    [
        (p.downloads, KnownFolder::Downloads),
        (p.desktop, KnownFolder::Desktop),
        (p.documents, KnownFolder::Documents),
        (p.pictures, KnownFolder::Pictures),
        (p.music, KnownFolder::Music),
        (p.videos, KnownFolder::Videos),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, kind)| kind)
    .collect()
}

/// The places that visited folders are checked against. `None` when Windows does not tell them.
fn places() -> Option<visited::Places> {
    let profile = sys::known_folder(KnownFolder::Profile)?;
    let windows = sys::windows_folder()?;
    let program_data = sys::known_folder(KnownFolder::ProgramData)?;
    let program_files = [KnownFolder::ProgramFiles, KnownFolder::ProgramFilesX86]
        .into_iter()
        .filter_map(sys::known_folder)
        .collect();
    Some(visited::Places::new(&profile, &windows, program_files, &program_data))
}

/// The drives that the user switched off, and with `paused` also those that he paused. A drive that was
/// never on, such as that of Windows, is not among them.
fn stopped<'a>(
    settings: &Settings,
    drives: impl Iterator<Item = &'a VolumeInfo>,
    paused: bool,
) -> Vec<String> {
    let off = |key| settings.index.volumes.iter().any(|v| v.key == key && (!v.enabled || paused && v.paused));
    drives.filter(|d| d.is_drive() && off(d.key)).map(|d| d.root.clone()).collect()
}

/// Visited folders that may be indexed now. Nothing while history is off, and nothing on a drive that is
/// `stopped`.
fn visited_wanted(settings: &Settings, stopped: &[String]) -> Vec<String> {
    if !settings.index.visited_folders || !settings.privacy.history_enabled {
        return Vec::new();
    }
    match places() {
        Some(places) => {
            let mut all = visited::allowed(&settings.index.visited, &places, &settings.index.exclusions);
            all.retain(|v| !stopped.iter().any(|drive| visited::is_within(v, drive)));
            all
        }
        None => Vec::new(),
    }
}

/// Whether `root` lies inside one of `roots`, which are indexed. Its files are found through that one.
fn inside_other(root: &str, roots: &[String]) -> bool {
    roots.iter().any(|r| !same_folder(r, root) && visited::is_within(root, r))
}

/// A folder that has a row of its own only when the user listed it; the rest have their own
/// switches (personal folders) or their own list (visited folders).
fn hidden_row_in(settings: &Settings, root: &str, personal: &[String]) -> bool {
    let listed = settings.index.extra_folders.iter().any(|f| same_folder(f, root));
    let by_switch = personal.iter().any(|p| same_folder(p, root));
    let visited = settings.index.visited.iter().any(|v| same_folder(&v.path, root));
    !listed && (by_switch || visited)
}

/// A folder that was deleted, not one on a drive that can not be read now.
fn is_gone(folder: &str) -> bool {
    let drive = folder.get(..2).map(|d| format!("{d}\\"));
    !Path::new(folder).is_dir() && drive.is_some_and(|d| std::fs::read_dir(d).is_ok())
}

/// Whether the folder or one above it is hidden. The root of a drive is always marked as hidden.
fn in_hidden(folder: &str) -> bool {
    let marked = |p: &Path| p.metadata().is_ok_and(|m| m.file_attributes() & ATTR_HIDDEN_OR_SYSTEM != 0);
    Path::new(folder).ancestors().filter(|p| p.parent().is_some()).any(marked)
}

/// The key of a folder that was in the list of visited folders, if nothing wants its index any more.
fn dropped(folder: &str, now: &Settings) -> Option<u64> {
    let wanted = now.index.visited.iter().any(|v| same_folder(&v.path, folder))
        || now.index.extra_folders.iter().any(|f| same_folder(f, folder))
        || personal_wanted(now).iter().any(|p| same_folder(p, folder));
    (!wanted).then(|| fs::folder_key(folder)).flatten()
}

/// Same folder, ignoring case and a trailing separator.
fn same_folder(a: &str, b: &str) -> bool {
    a.trim_end_matches('\\').eq_ignore_ascii_case(b.trim_end_matches('\\'))
}

/// The stored settings, and whether the file may be written again. A file that is only locked, by a
/// backup for example, is tried again; if it stays unreadable or is damaged, nothing is remembered in
/// this session, because the user may have turned that off.
fn load_settings(path: &Path) -> (Settings, LoadNote) {
    let (mut settings, note) = retrying(|| Settings::load(path));
    if matches!(note, LoadNote::Unreadable { .. } | LoadNote::Corrupt { .. }) {
        settings.privacy.history_enabled = false;
        settings.updates.automatic = false;
    }
    (settings, note)
}

/// Loads again for about a second while another program holds the file.
fn retrying<T>(mut load: impl FnMut() -> (T, LoadNote)) -> (T, LoadNote) {
    for _ in 0..10 {
        let (value, note) = load();
        if !matches!(note, LoadNote::Unreadable { .. }) {
            return (value, note);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    load()
}

/// The version on the first line, then the keys of the drives that it has compared.
const CHECKED_FILE: &str = "index-checked-by.txt";

/// Which indexes this version has compared with their drives.
#[derive(Default)]
struct Check {
    done: Vec<u64>,
    /// Slots that were told to, in this session.
    asked: Vec<u16>,
}

impl Check {
    fn of(text: &str) -> Check {
        let mut lines = text.lines();
        let same = lines.next() == Some(env!("CARGO_PKG_VERSION"));
        let done = if same { lines.filter_map(|l| l.parse().ok()).collect() } else { Vec::new() };
        Check { done, asked: Vec::new() }
    }

    fn to_text(&self) -> String {
        let keys = self.done.iter().map(|k| format!("\n{k}"));
        std::iter::once(env!("CARGO_PKG_VERSION").to_string()).chain(keys).collect()
    }
}

impl Core {
    pub fn start(data: PathBuf, notify: Arc<dyn Fn(Notice) + Send + Sync>) -> io::Result<Arc<Core>> {
        std::fs::create_dir_all(&data)?;
        let (mut settings, note) = load_settings(&data.join("settings.json"));
        // Windows decides this one: the installer or the Task Manager may have changed it.
        settings.general.start_with_windows = window::autostart_enabled();
        let (mut history, _) =
            retrying(|| history::load_history(&data.join("history.json"), settings.privacy.history_enabled));
        let (baskets, _) = retrying(|| Baskets::load(&data.join(BASKETS_FILE)));
        let start_problem = match note {
            LoadNote::Unreadable { .. } => {
                Some("Another program holds the settings file. Nothing is indexed or saved until Fynder is started again.")
            }
            LoadNote::Corrupt { .. } => {
                Some("The settings file was damaged and set aside. Fynder uses the defaults, with history off.")
            }
            _ => None,
        };
        // "Off" is only a guess then, and no reason to delete anything.
        history.purge &= start_problem.is_none();
        let config = EngineConfig {
            data_dir: index_dir(&data),
            exclusions: engine_exclusions(&settings),
            high_priority: priority_folders(&settings),
            low_priority: Vec::new(),
            search_threads: 0,
        };
        let events = notify.clone();
        let engine = Engine::new(config, move |e| {
            events(match e {
                EngineEvent::Status(_) => Notice::Status,
                EngineEvent::Changed(_) => Notice::Changed,
            })
        })?;
        let ready = notify.clone();
        Ok(Arc::new(Core {
            updates: Updates::new(data.join("update")),
            data,
            engine,
            explorer: ExplorerService::start()?,
            icons: IconCache::new(move |key| ready(Notice::Icon(key.clone()))),
            input: OnceLock::new(),
            settings: RwLock::new(Arc::new(settings)),
            save_lock: Mutex::new(()),
            settings_dirty: AtomicBool::new(false),
            apply_lock: Mutex::new(()),
            history_dirty: AtomicBool::new(history.purge),
            history: Mutex::new(history),
            apps: RwLock::default(),
            mounted: Mutex::default(),
            syncing: Mutex::default(),
            looking: AtomicBool::new(false),
            volumes: RwLock::default(),
            may_save: !matches!(note, LoadNote::Unreadable { .. }),
            start_problem,
            history_told: AtomicBool::new(false),
            notify,
            stopping: AtomicBool::new(false),
            user_jobs: AtomicUsize::new(0),
            done: Mutex::default(),
            baskets: Mutex::new(baskets),
            baskets_dirty: AtomicBool::new(false),
            baskets_told: AtomicBool::new(false),
        }))
    }

    // ---- settings -----------------------------------------------------------------------------

    pub fn settings(&self) -> Arc<Settings> {
        self.settings.read().clone()
    }

    /// Changes, validates and saves the settings and applies what the index needs. Returns the old
    /// and the new settings so that the caller can apply the rest.
    pub fn change_settings(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Settings),
    ) -> (Arc<Settings>, Arc<Settings>) {
        let (old, new) = {
            let mut guard = self.settings.write();
            let old = guard.clone();
            let mut next = (*old).clone();
            change(&mut next);
            next.validate();
            *guard = Arc::new(next);
            (old, guard.clone())
        };
        if *old == *new {
            return (old, new);
        }
        self.settings_dirty.store(true, Relaxed);
        if old.privacy != new.privacy {
            let mut h = self.history.lock();
            history::apply_privacy(&mut h, new.privacy.history_enabled);
            h.seen_until = format::now();
            drop(h);
            self.history_dirty.store(true, Relaxed);
        }
        let core = self.clone();
        let (before, after) = (old.clone(), new.clone());
        self.run("settings", move || {
            core.save_settings();
            let (a, b) = (&before.index, &after.index);
            core.apply_in_order(|now| {
                if engine_exclusions(&before) != engine_exclusions(&after)
                    || a.priority_folders != b.priority_folders
                {
                    core.engine.configure(|c| {
                        c.exclusions = engine_exclusions(now);
                        c.high_priority = priority_folders(now);
                    });
                }
                if a != b {
                    core.sync_volumes();
                }
                // Also of folders that were not in use since the start. What is in use stays.
                for key in a.visited.iter().filter_map(|v| dropped(&v.path, now)) {
                    core.engine.forget(key);
                }
            });
        });
        (old, new)
    }

    fn save_settings(&self) {
        if !self.may_save {
            return self.tell("Settings are not saved", "The settings file could not be read at the start.");
        }
        let _one_at_a_time = self.save_lock.lock();
        self.write_settings();
    }

    /// The caller holds `save_lock`.
    fn write_settings(&self) {
        if !self.settings_dirty.swap(false, Relaxed) {
            return;
        }
        if let Err(e) = self.settings().save(&self.data.join("settings.json")) {
            self.settings_dirty.store(true, Relaxed);
            self.tell("Settings could not be saved", &e.to_string());
        }
    }

    /// One change at a time, each with the settings of the moment, so that a thread that runs late
    /// can not bring older ones back.
    fn apply_in_order(&self, apply: impl FnOnce(&Settings)) {
        let _in_order = self.apply_lock.lock();
        apply(&self.settings());
    }

    /// Writes what is not on the disk yet, at quit and at sign-out. Waits a little for a save that is
    /// running.
    pub fn save_pending(&self) {
        if self.may_save {
            let Some(_one_at_a_time) = self.save_lock.try_lock_for(Duration::from_secs(2)) else { return };
            self.write_settings();
        }
        self.save_history();
    }

    // ---- background work ----------------------------------------------------------------------

    /// Runs a job that may block on a thread of its own.
    pub fn run(&self, name: &str, job: impl FnOnce() + Send + 'static) {
        self.try_run(name, job);
    }

    /// Like `run`. False: the job will never run.
    pub fn try_run(&self, name: &str, job: impl FnOnce() + Send + 'static) -> bool {
        let started = std::thread::Builder::new().name(name.into()).spawn(job);
        if let Err(e) = &started {
            self.tell("Windows is out of resources", &e.to_string());
        }
        started.is_ok()
    }

    /// Like `run`, for work on the user's files. Fynder does not end for an update while one runs.
    pub fn run_user_job(self: &Arc<Self>, name: &str, job: impl FnOnce() + Send + 'static) {
        self.user_jobs.fetch_add(1, Relaxed);
        // Also counted down if the job never runs: the closure is dropped then.
        let counted = UserJob(self.clone());
        self.run(name, move || {
            let _counted = counted;
            job();
        });
    }

    pub fn user_job_running(&self) -> bool {
        self.user_jobs.load(Relaxed) > 0
    }

    /// Tells the windows that something changed.
    pub fn announce(&self, notice: Notice) {
        (self.notify)(notice)
    }

    /// A message for the user when no window is there to show it.
    pub fn tell(&self, title: &str, text: &str) {
        if let Some(input) = self.input.get() {
            input.notify(title, text);
        }
    }

    /// Loads apps, mounts volumes and then looks for new drives and programs now and then.
    pub fn spawn_maintenance(self: &Arc<Self>) {
        let core = self.clone();
        self.run("maintenance", move || core.maintain());
    }

    fn maintain(self: &Arc<Self>) {
        if let Some(why) = self.start_problem {
            self.tell("The settings could not be read", why);
        }
        if self.history.lock().unread {
            self.tell(
                "The history could not be read",
                "Another program may hold the file. It is left as it is, and nothing is remembered until Fynder is started again.",
            );
        }
        let mut drives = sys::drive_mask();
        self.sync_volumes();
        let mut check = Check::of(&std::fs::read_to_string(self.data.join(CHECKED_FILE)).unwrap_or_default());
        self.check_after_update(&mut check);
        let mut token = apps::watch_token();
        self.reload_apps();
        let (mut saved, mut looked) = (Instant::now(), Instant::now());
        let mut visit = Visit::default();
        self.note_opened_files();
        while !self.stopping.load(Relaxed) {
            std::thread::park_timeout(Duration::from_secs(2));
            self.updates.tick(self);
            self.check_after_update(&mut check);
            self.note_folder(&mut visit);
            let mask = sys::drive_mask();
            let changed = mask != drives;
            let missing = !changed && looked.elapsed() > Duration::from_secs(60) && self.missing_folders();
            if changed || missing {
                drives = mask;
                self.sync_volumes();
                if missing {
                    self.forget_gone_visited();
                }
            }
            if looked.elapsed() > Duration::from_secs(60) {
                looked = Instant::now();
                self.note_opened_files();
                let now = apps::watch_token();
                if now != token {
                    token = now;
                    self.reload_apps();
                }
            }
            if saved.elapsed() > Duration::from_secs(10) {
                saved = Instant::now();
                self.save_history();
            }
        }
    }

    /// After an update every index is compared with its drive once, so that nothing that an earlier
    /// version missed or got wrong stays. A drive counts once a scan of it succeeded; the others are
    /// checked at a later start. Indexes made with other rules are built anew by the engine itself.
    fn check_after_update(&self, check: &mut Check) {
        let volumes = self.volumes();
        let status = self.engine.status();
        let before = check.done.len();
        for m in &volumes {
            let Some(slot) = m.slot.filter(|_| !check.done.contains(&m.info.key)) else { continue };
            if status.iter().any(|s| s.slot == slot && s.last_scan.is_some()) {
                check.done.push(m.info.key);
            } else if !check.asked.contains(&slot) {
                check.asked.push(slot);
                self.engine.check(slot);
            }
        }
        if check.done.len() != before {
            let _ = launcher_core::write_atomic(&self.data.join(CHECKED_FILE), check.to_text().as_bytes());
        }
    }

    /// Remembers the folder in the front Explorer window once it was there for two rounds, so that
    /// folders which are only passed through do not count.
    fn note_folder(self: &Arc<Self>, last: &mut Visit) {
        let now = window::explorer_in_front();
        if now != last.window {
            *last = Visit { window: now, noted: false };
            return;
        }
        let Some((hwnd, _)) = last.window.as_ref().filter(|_| !last.noted) else { return };
        last.noted = true;
        if !self.settings().privacy.history_enabled {
            return;
        }
        if let Ok(Some(folder)) = self.explorer.active_folder(*hwnd) {
            self.record_visit(&folder, format::now());
            self.note_visited(&folder);
        }
    }

    /// A folder the user stays in, that the index does not know, is indexed in the background from
    /// then on (docs/DECISIONS.md, 2026-12-26). Only with history on, and only fixed local folders
    /// that the rules in `launcher_core::visited` allow.
    pub fn note_visited(self: &Arc<Self>, folder: &str) {
        let settings = self.settings();
        if !settings.index.visited_folders || !settings.privacy.history_enabled {
            return;
        }
        let Some(places) = places() else { return };
        let Ok(info) = fs::folder_root(folder) else { return };
        if info.network || info.removable {
            return;
        }
        let drives = self.volumes();
        if stopped(&settings, drives.iter().map(|m| &m.info), true)
            .iter()
            .any(|d| visited::is_within(folder, d))
        {
            return;
        }
        let known = settings.index.visited.iter().any(|v| same_folder(&v.path, folder));
        if !known {
            if visited::refusal(folder, &places, &settings.index.exclusions, in_hidden(folder)).is_some() {
                return;
            }
            // Inside a drive or a folder that is indexed already: found through it.
            let indexed = self.volumes().into_iter().filter(|m| m.slot.is_some()).map(|m| m.info.root);
            if indexed.into_iter().any(|root| visited::is_within(folder, &root)) {
                return;
            }
        }
        let now = format::now();
        self.change_settings(|s| {
            visited::visit(&mut s.index.visited, folder, now);
        });
    }

    /// Takes over files and folders that Windows lists as recently used since the last time. What was
    /// opened before the history was cleared, or while it was off, is never taken.
    fn note_opened_files(&self) {
        if !self.settings().privacy.history_enabled {
            self.history.lock().seen_until = format::now();
            return;
        }
        // Only what the index knows is taken, so wait until it is there.
        if self.summary().busy {
            return;
        }
        let after = self.history.lock().seen_until;
        let list = recent::list(after, 200);
        for r in &list {
            let hit = self.engine.lookup(&r.path);
            let mut h = self.history.lock();
            // Cleared or switched off meanwhile.
            if h.seen_until != after {
                return;
            }
            if let Some(hit) = hit {
                h.usage.record_visit(hit.id, &hit.path, hit.is_dir(), r.opened);
            }
        }
        if let Some(newest) = list.iter().map(|r| r.opened).max() {
            let mut h = self.history.lock();
            if h.seen_until == after {
                h.seen_until = newest;
                self.history_dirty.store(true, Relaxed);
            }
        }
    }

    pub fn shutdown(&self) {
        if self.stopping.swap(true, Relaxed) {
            return;
        }
        self.updates.stop();
        if let Some(input) = self.input.get() {
            input.shutdown();
        }
        self.save_pending();
        self.engine.shutdown();
    }

    // ---- volumes ------------------------------------------------------------------------------

    /// Whether a volume is indexed with these settings when the user has not decided otherwise. The
    /// drive that holds Windows follows `index.system_drive`, and is off by default.
    pub fn wants(settings: &Settings, info: &VolumeInfo, extra: bool) -> bool {
        wants_on(settings, info, extra, &system_drive())
    }

    /// The drive that holds Windows.
    pub fn is_system_drive(info: &VolumeInfo) -> bool {
        info.is_drive() && info.root.eq_ignore_ascii_case(&system_drive())
    }

    /// Built-in drives that are not indexed, such as "C:" or "C:, F:".
    pub fn unsearched(&self) -> Option<String> {
        let off = |m: &Mounted| m.slot.is_none() && m.info.is_drive() && !m.info.removable && !m.info.network;
        let drives: Vec<String> =
            self.volumes.read().iter().filter(|m| off(m)).map(|m| m.info.root.clone()).collect();
        (!drives.is_empty()).then(|| drives.join(", "))
    }

    /// Tells which folders the drive list leaves out: they have their own switch or list instead.
    pub fn hidden_rows(settings: &Settings) -> impl Fn(&str) -> bool + '_ {
        let personal = personal_wanted(settings);
        move |root| hidden_row_in(settings, root, &personal)
    }

    fn missing_folders(&self) -> bool {
        let settings = self.settings();
        let mounted = self.mounted.lock();
        let off = stopped(&settings, mounted.iter().map(|m| &m.info), false);
        let missing = |folder: &str| !mounted.iter().any(|m| same_folder(&m.info.root, folder));
        settings.index.extra_folders.iter().any(|f| missing(f))
            || personal_wanted(&settings).iter().any(|p| missing(p))
            || visited_wanted(&settings, &off).iter().any(|v| missing(v))
            // A visited folder that was deleted is looked for: it leaves the list.
            || settings.index.visited.iter().any(|v| is_gone(&v.path))
    }

    /// Removes visited folders that were deleted. Called when the check above finds some.
    fn forget_gone_visited(self: &Arc<Self>) {
        let gone: Vec<String> = self
            .settings()
            .index
            .visited
            .iter()
            .filter(|v| is_gone(&v.path))
            .map(|v| v.path.clone())
            .collect();
        if !gone.is_empty() {
            self.change_settings(|s| s.index.visited.retain(|v| !gone.contains(&v.path)));
        }
    }

    /// Brings the engine's volumes in line with the drives and the settings. Blocks on the disk.
    pub fn sync_volumes(&self) {
        // Without the settings it is not known what the user left out.
        if !self.may_save {
            return;
        }
        let _one_at_a_time = self.syncing.lock();
        let settings = self.settings();
        let mut found: Vec<(VolumeInfo, bool)> = fs::list_volumes().into_iter().map(|v| (v, false)).collect();
        // Personal and visited folders are mounted like extra folders. A folder that is listed twice
        // has one key, and one entry is kept.
        let mut folders = settings.index.extra_folders.clone();
        folders.extend(personal_wanted(&settings));
        folders.extend(visited_wanted(&settings, &stopped(&settings, found.iter().map(|(v, _)| v), false)));
        for folder in &folders {
            if let Ok(info) = fs::folder_root(folder) {
                // The two entries may differ in upper and lower case.
                if !found.iter().any(|(v, _)| v.key == info.key) {
                    found.push((info, true));
                }
            }
        }
        let mut mounted = self.mounted.lock();
        let before: Vec<_> = mounted.iter().map(|m| (m.info.key, m.slot)).collect();
        // Gone drives stay, so that their last known content can still be found. Removed folders go.
        mounted.retain(|m| {
            // A listed folder that can not be opened now is offline, for example a network share.
            let known = !m.extra
                || found.iter().any(|(v, _)| v.key == m.info.key)
                || folders.iter().any(|f| same_folder(f, &m.info.root));
            if !known {
                if let Some(slot) = m.slot {
                    self.engine.remove_volume(slot, true);
                }
            }
            known
        });
        for (info, extra) in found {
            match mounted.iter_mut().find(|m| m.info.key == info.key) {
                // The same volume under another letter: paths changed, so it is mounted again.
                Some(m) if !same_folder(&m.info.root, &info.root) => {
                    if let Some(slot) = m.slot.take() {
                        self.engine.remove_volume(slot, false);
                    }
                    m.info = info;
                }
                Some(m) => m.info = info,
                None => mounted.push(Mounted { info, slot: None, extra }),
            }
        }
        let drives: Vec<String> = mounted
            .iter()
            .filter(|m| !m.extra && Core::wants(&settings, &m.info, false))
            .map(|m| m.info.root.to_lowercase())
            .collect();
        let in_drive =
            |m: &Mounted| drives.iter().any(|d| m.info.root.to_lowercase().starts_with(&format!("{d}\\")));
        // Folders that will be indexed. A folder inside one of them is found through it, so that
        // nothing is found twice; the folders are nested only through this list.
        let active: Vec<String> = mounted
            .iter()
            .filter(|m| m.extra && !in_drive(m) && Core::wants(&settings, &m.info, true))
            .map(|m| m.info.root.clone())
            .collect();
        for m in mounted.iter_mut() {
            let covered = m.extra && (in_drive(m) || inside_other(&m.info.root, &active));
            let wanted = !covered && Core::wants(&settings, &m.info, m.extra);
            match (wanted, m.slot) {
                (true, None) => {
                    let mut provider = volumes::provider(m.info.clone(), engine_exclusions(&settings));
                    // A folder the user stayed in is indexed in the background, like a check.
                    if settings.index.visited.iter().any(|v| same_folder(&v.path, &m.info.root)) {
                        provider = volumes::background(provider);
                    }
                    match self.engine.add_volume(provider) {
                        Ok(slot) => {
                            m.slot = Some(slot);
                            let paused =
                                settings.index.volumes.iter().any(|v| v.key == m.info.key && v.paused);
                            if paused {
                                self.engine.pause(slot);
                            }
                        }
                        Err(e) => self.tell(&format!("{} can not be indexed", m.info.root), &e.to_string()),
                    }
                }
                (false, Some(slot)) => {
                    self.engine.remove_volume(slot, true);
                    m.slot = None;
                }
                // From an earlier start with other settings, or an earlier version that indexed C:. If the
                // settings were damaged, "not wanted" is only a guess.
                (false, None) if self.start_problem.is_none() => self.engine.forget(m.info.key),
                _ => {}
            }
        }
        let changed = before != mounted.iter().map(|m| (m.info.key, m.slot)).collect::<Vec<_>>();
        self.volumes.write().clone_from(&mounted);
        drop(mounted);
        if changed {
            (self.notify)(Notice::Volumes);
        }
    }

    /// Looks for drives whose letter was there before they could be read: BitLocker was unlocked or a
    /// card was put into its reader, and Windows does not say so. `Notice::Volumes` follows if there are.
    pub fn look_for_drives(self: &Arc<Self>) {
        let offline = self.offline_slots();
        let mut known = self.volumes();
        known.retain(|m| m.slot.is_none_or(|s| !offline.contains(&s)));
        if places::unknown(sys::drive_mask(), &known).is_empty() || self.looking.swap(true, Relaxed) {
            return;
        }
        let core = self.clone();
        let started = self.try_run("drives", move || {
            core.sync_volumes();
            core.looking.store(false, Relaxed);
        });
        if !started {
            self.looking.store(false, Relaxed);
        }
    }

    /// Volumes that can not be reached at the moment. Their last known files are still found.
    pub fn offline_slots(&self) -> Vec<u16> {
        let status = self.engine.status();
        status.iter().filter(|v| v.state == VolumeState::Offline).map(|v| v.slot).collect()
    }

    pub fn volumes(&self) -> Vec<Mounted> {
        self.volumes.read().clone()
    }

    /// Changes the stored switches of one volume.
    pub fn change_volume(self: &Arc<Self>, key: u64, change: impl FnOnce(&mut VolumeSetting)) {
        let known = self.volumes.read().iter().find(|m| m.info.key == key).cloned();
        self.change_settings(|s| {
            let enabled = known.is_none_or(|m| Core::wants(s, &m.info, m.extra));
            let list = &mut s.index.volumes;
            let i = list.iter().position(|v| v.key == key).unwrap_or_else(|| {
                list.push(VolumeSetting { key, enabled, ..Default::default() });
                list.len() - 1
            });
            change(&mut list[i]);
        });
    }

    pub fn set_paused(self: &Arc<Self>, key: u64, paused: bool) {
        self.change_volume(key, |v| v.paused = paused);
        let slot = self.volumes.read().iter().find(|m| m.info.key == key).and_then(|m| m.slot);
        match slot {
            Some(slot) if paused => self.engine.pause(slot),
            Some(slot) => self.engine.resume(slot),
            None => {}
        }
    }

    pub fn pause_all(self: &Arc<Self>, paused: bool) {
        for m in self.volumes() {
            if m.slot.is_some() {
                self.set_paused(m.info.key, paused);
            }
        }
    }

    /// A new scan with the user's own rights.
    pub fn rebuild(&self, key: u64) {
        if let Some(slot) = self.volumes().iter().find(|m| m.info.key == key).and_then(|m| m.slot) {
            self.engine.rebuild(slot);
        }
    }

    /// Drives that a turbo scan can read: slot and letter.
    fn turbo_drives(&self) -> Vec<(u16, char)> {
        let ntfs = |v: &VolumeInfo| {
            v.is_drive() && !v.network && !v.removable && v.file_system.eq_ignore_ascii_case("NTFS")
        };
        self.volumes()
            .iter()
            .filter(|m| ntfs(&m.info))
            .filter_map(|m| Some((m.slot?, m.info.root.chars().next()?)))
            .collect()
    }

    /// Only a program that nobody but administrators can change may ask for administrator rights:
    /// anything else could have been replaced by another program of the user.
    pub fn can_turbo(&self) -> bool {
        static PROTECTED: LazyLock<bool> = LazyLock::new(elevated::exe_is_protected);
        *PROTECTED && !self.turbo_drives().is_empty()
    }

    /// Reads the file tables of all local NTFS drives. Shows one UAC prompt, so only call it for a
    /// click on the button. What this user may not list is left out before it reaches the index.
    pub fn turbo_scan(self: &Arc<Self>) {
        if !self.can_turbo() {
            return self.tell(
                "The turbo scan is not available",
                "Not in this installation; the normal scan works. Run Setup again and choose \"for all users\".",
            );
        }
        let core = self.clone();
        self.run("turbo", move || {
            let drives = core.turbo_drives();
            let letters: Vec<char> = drives.iter().map(|d| d.1).collect();
            let session = match Session::start(&letters) {
                Ok(session) => Arc::new(session),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return,
                Err(e) => return core.tell("The turbo scan could not start", &e.to_string()),
            };
            for (slot, letter) in drives {
                let session = session.clone();
                core.engine.scan_with(
                    slot,
                    Box::new(move |sink, progress, cancel| session.scan(letter, sink, progress, cancel)),
                );
            }
        });
    }

    pub fn rebuild_all(self: &Arc<Self>) {
        // A rebuild would end the pause of a paused drive.
        let paused =
            |slot| self.engine.status().iter().any(|v| v.slot == slot && v.state == VolumeState::Paused);
        for slot in self.volumes().iter().filter_map(|m| m.slot).filter(|&s| !paused(s)) {
            self.engine.rebuild(slot);
        }
    }

    pub fn summary(&self) -> Summary {
        let status = self.engine.status();
        let total: usize = status.iter().map(|v| v.records).sum();
        // A drive that is only compared with its index is as good as ready.
        let indexing = |v: &&VolumeStatus| v.state == VolumeState::Scanning && !v.checking;
        let scanning: Vec<_> = status.iter().filter(indexing).collect();
        let failed = status.iter().find_map(|v| match &v.state {
            VolumeState::Failed(_) => Some(v.info.root.clone()),
            _ => None,
        });
        let paused = !status.is_empty() && status.iter().all(|v| v.state == VolumeState::Paused);
        let mut out = Summary { progress: -1.0, paused, ..Default::default() };
        if let Some(first) = scanning.first() {
            let scanned: u64 = scanning.iter().map(|v| v.scanned).sum();
            let known: usize = scanning.iter().map(|v| v.records).sum();
            let place = match scanning.len() {
                1 => first.info.root.clone(),
                n => format!("{n} drives"),
            };
            out.busy = true;
            out.text = match scanned {
                0 => format!("Indexing {place}"),
                n => format!("Indexing {place}, {} items", format::count(n as usize)),
            };
            if known > 0 {
                out.progress = (scanned as f32 / known as f32).min(0.99);
            }
        } else if status.is_empty() || status.iter().any(|v| v.state == VolumeState::Starting) {
            (out.busy, out.text) = (true, "Starting".into());
        } else if let Some(root) = failed {
            (out.warning, out.text) = (true, format!("{root} could not be indexed"));
        } else if paused {
            out.text = "Indexing paused".into();
        } else {
            out.text = format::plural(total, "item", "items");
        }
        out
    }

    // ---- applications -------------------------------------------------------------------------

    pub fn reload_apps(&self) {
        let list = match apps::list() {
            Ok(list) => list,
            Err(e) => return self.tell("The list of apps could not be read", &e.message()),
        };
        let to_app = |entry: AppEntry| App {
            id: app_id(&entry),
            folded: text::fold(&entry.name).into_bytes(),
            entry: Arc::new(entry),
        };
        *self.apps.write() = Arc::new(list.into_iter().map(to_app).collect());
    }

    pub fn apps(&self) -> Arc<Vec<App>> {
        self.apps.read().clone()
    }

    pub fn app_by_id(&self, id: StableId) -> Option<Arc<AppEntry>> {
        self.apps.read().iter().find(|a| a.id == id).map(|a| a.entry.clone())
    }

    // ---- history ------------------------------------------------------------------------------

    pub fn with_history<T>(&self, f: impl FnOnce(&History) -> T) -> T {
        f(&self.history.lock())
    }

    /// Remembers that an item was opened for a query, unless the user turned that off.
    pub fn record_open(&self, item: &Item, query: &str) {
        // Drives have a list of their own.
        if item.is_drive() {
            return;
        }
        let Some((id, path)) = self.identity(item) else { return };
        let mut h = self.history.lock();
        if h.usage.enabled {
            h.usage.record_open(id, &path, item.is_dir(), query, format::now());
            h.queries.record(query, true);
            self.history_dirty.store(true, Relaxed);
        }
    }

    /// Only what the index knows is remembered, so nothing is read from the disk or the network.
    fn record_visit(&self, path: &str, at: i64) {
        if let Some(hit) = self.engine.lookup(path) {
            self.history.lock().usage.record_visit(hit.id, &hit.path, hit.is_dir(), at);
            self.history_dirty.store(true, Relaxed);
        }
    }

    pub fn is_favorite(&self, item: &Item) -> bool {
        item.id().is_some_and(|id| self.history.lock().usage.is_favorite(id))
    }

    pub fn set_favorite(&self, item: &Item, on: bool) {
        let Some((id, path)) = self.identity(item) else { return };
        self.history.lock().usage.set_favorite(id, &path, item.is_dir(), on);
        self.history_dirty.store(true, Relaxed);
    }

    /// Moves a favorite to the place of another one.
    pub fn move_favorite(&self, id: StableId, to: StableId) {
        self.history.lock().usage.move_favorite(id, to);
        self.history_dirty.store(true, Relaxed);
    }

    /// The items with all these tags. A few are looked for where they are now: a program that saves by
    /// writing a new file gives it another id.
    pub fn tagged(&self, tags: &[String]) -> Vec<StableId> {
        let entries: Vec<UsageEntry> =
            self.with_history(|h| h.usage.tagged(tags).into_iter().cloned().collect());
        if entries.len() > LOCATE_MAX {
            return entries.iter().map(|e| e.id).collect();
        }
        entries.iter().map(|e| self.locate(e).map_or(e.id, |hit| hit.id)).collect()
    }

    /// Items that were saved as a new file have a new id. Their tags are found by the path.
    pub fn know_again(&self, items: impl Iterator<Item = (StableId, String)>) {
        let at: HashMap<String, StableId> = items.map(|(id, path)| (text::fold(&path), id)).collect();
        let lost: Vec<UsageEntry> = self.with_history(|h| {
            let tagged = h.usage.entries().iter().filter(|e| !e.tags.is_empty());
            tagged.filter(|e| at.get(&text::fold(&e.path)).is_some_and(|id| *id != e.id)).cloned().collect()
        });
        for e in &lost {
            self.locate(e);
        }
    }

    /// Changes the tags of items. False: they can not be remembered, and the user was told.
    pub fn change_tags(&self, items: &[Item], add: &[String], remove: &[String]) -> bool {
        let mut h = self.history.lock();
        if h.unread || !self.may_save {
            drop(h);
            self.tell("The tags were not saved", "Fynder's file could not be read. Start Fynder again.");
            return false;
        }
        for item in items {
            if let (Some(id), Some(path)) = (item.id(), item.path()) {
                h.usage.change_tags(id, &path.to_string_lossy(), item.is_dir(), add, remove);
            }
        }
        drop(h);
        self.history_dirty.store(true, Relaxed);
        true
    }

    // ---- the baskets --------------------------------------------------------------------------

    /// Items in the current basket.
    pub fn basket_len(&self) -> usize {
        self.baskets.lock().here().items.len()
    }

    /// Name and number of items of each basket, and which one is the current one. The first has no name.
    pub fn baskets(&self) -> (Vec<(String, usize)>, usize) {
        let all = self.baskets.lock();
        (all.list().iter().map(|b| (b.name.clone(), b.items.len())).collect(), all.current())
    }

    pub fn with_baskets<R>(&self, change: impl FnOnce(&mut Baskets) -> R) -> R {
        let out = change(&mut self.baskets.lock());
        self.baskets_dirty.store(true, Relaxed);
        out
    }

    /// Adds these, or takes them out if all of them are in it. False: the basket is full.
    pub fn change_basket(&self, items: &[(StableId, PathBuf)]) -> bool {
        let items: Vec<_> = items.iter().map(|(id, p)| (*id, p.to_string_lossy().into_owned())).collect();
        self.with_baskets(|b| b.change(&items))
    }

    /// The items in the basket, as the index knows them now. One that was saved as a new file or moved to
    /// another drive has another id, and is found by its path.
    pub fn basket_ids(&self) -> Vec<StableId> {
        let mut basket = self.baskets.lock().here().items.clone();
        let mut changed = HashMap::new();
        for (id, path) in &mut basket {
            if self.engine.lookup_id(*id).is_none() {
                if let Some(hit) = self.engine.lookup(path) {
                    changed.insert(*id, hit.id);
                    *id = hit.id;
                }
            }
        }
        if !changed.is_empty() {
            self.with_baskets(|b| b.new_ids(&changed));
        }
        basket.into_iter().map(|(id, _)| id).collect()
    }

    /// Items have another path now.
    pub fn basket_moved(&self, changes: &[Change]) {
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let to = changes.iter().map(|c| (text::fold(&text(&c.from)), text(&c.to))).collect();
        self.with_baskets(|b| b.moved(&to));
    }

    pub fn record_destination(&self, folder: &str) {
        self.history.lock().record_destination(folder);
        self.history_dirty.store(true, Relaxed);
    }

    /// Items were moved, each from one path to another. What the user gave them follows as soon as the
    /// index knows them there; on another drive they have a new id. Blocks: worker threads only.
    pub fn follow_moved(&self, moved: &[(StableId, PathBuf)]) {
        let mut left: Vec<&(StableId, PathBuf)> = self.with_history(|h| {
            let kept = |id| h.usage.is_favorite(id) || !h.usage.tags_of(id).is_empty();
            moved.iter().filter(|(id, _)| kept(*id)).collect()
        });
        for _ in 0..20 {
            left.retain(|(id, path)| {
                let path = path.to_string_lossy();
                let Some(hit) = self.engine.lookup(&path) else { return true };
                self.history.lock().usage.found_again(*id, hit.id, &hit.path);
                self.history_dirty.store(true, Relaxed);
                false
            });
            if left.is_empty() || self.stopping.load(Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Where a remembered item is now. What changed is remembered.
    pub fn locate(&self, e: &UsageEntry) -> Option<Hit> {
        let at_path = self.engine.lookup(&e.path);
        if at_path.as_ref().is_some_and(|h| h.id == e.id) {
            return at_path;
        }
        let hit = current(e, at_path, || self.engine.lookup_id(e.id))?;
        self.history.lock().usage.found_again(e.id, hit.id, &hit.path);
        self.history_dirty.store(true, Relaxed);
        Some(hit)
    }

    /// An item that came from somewhere else than the index is looked up there first.
    fn identity(&self, item: &Item) -> Option<(StableId, String)> {
        let path = match item.path() {
            Some(p) => p.to_string_lossy().into_owned(),
            None => item.name.clone(),
        };
        let id = item.id().or_else(|| self.engine.lookup(&path).map(|h| h.id))?;
        Some((id, path))
    }

    /// Whether the history is gone from the disk too.
    pub fn clear_history(self: &Arc<Self>) -> bool {
        if !self.may_save || self.history.lock().unread {
            self.tell(
                "The history was not cleared",
                "Another program holds the settings or the history file. Start Fynder again.",
            );
            return false;
        }
        // The visited folders are history too; their index goes with them.
        self.change_settings(|s| s.index.visited.clear());
        {
            let mut h = self.history.lock();
            history::clear_history(&mut h);
            h.seen_until = format::now();
        }
        self.history_dirty.store(true, Relaxed);
        self.save_history()
    }

    /// False if something could not be written.
    fn save_history(&self) -> bool {
        let baskets = self.save_baskets();
        self.write_history() && baskets
    }

    fn save_baskets(&self) -> bool {
        let _one_at_a_time = self.save_lock.lock();
        if !self.baskets_dirty.swap(false, Relaxed) {
            return true;
        }
        let copy = self.baskets.lock().clone();
        match copy.save(&self.data.join(BASKETS_FILE)) {
            Ok(()) => self.baskets_told.store(false, Relaxed),
            Err(e) => {
                self.baskets_dirty.store(true, Relaxed);
                if !self.baskets_told.swap(true, Relaxed) {
                    self.tell("The baskets could not be saved", &e.to_string());
                }
                return false;
            }
        }
        true
    }

    fn write_history(&self) -> bool {
        // Without the settings it is not known whether there may be a history, and a file that could not
        // be read is not replaced.
        if !self.may_save || self.history.lock().unread {
            return false;
        }
        // An older copy must not be written over a newer one, for example over a cleared history.
        let _one_at_a_time = self.save_lock.lock();
        if !self.history_dirty.swap(false, Relaxed) {
            return true;
        }
        let copy = self.history.lock().clone();
        match history::save_history(&self.data.join("history.json"), &copy) {
            Ok(()) => {
                self.history.lock().purge &= !copy.purge;
                self.history_told.store(false, Relaxed);
                true
            }
            Err(e) => {
                // Tried again soon, but told once.
                self.history_dirty.store(true, Relaxed);
                if !self.history_told.swap(true, Relaxed) {
                    self.tell("The history could not be saved", &e.to_string());
                }
                false
            }
        }
    }

    /// Score of an application for folded search terms, `None` if it does not match.
    pub fn score_app(app: &App, needles: &[Needle]) -> Option<i32> {
        if let Some(score) = score_name(&app.folded, app.entry.name.as_bytes(), needles) {
            return Some(score);
        }
        // `code` finds Visual Studio Code by its program name, `vsc` by its initials.
        app.entry
            .keywords
            .iter()
            .filter_map(|k| score_name(k.as_bytes(), k.as_bytes(), needles))
            .max()
            .map(|s| s - 300)
    }
}

impl Core {
    /// `chorme` is one letter off Chrome.
    pub fn is_similar_app(app: &App, needles: &[Needle]) -> bool {
        let (folded, orig) = (&app.folded[..], app.entry.name.as_bytes());
        let mask = matcher::char_mask(folded);
        let fits = |n: &Needle| {
            memchr::memmem::find(folded, &n.text).is_some()
                || matcher::score_typo(folded, orig, mask, n).is_some()
        };
        !needles.is_empty() && needles.iter().all(fits)
    }
}

/// Like `score_terms`, but an abbreviation has to begin where a word begins: `chrm` is Chrome, while
/// `report` is not b(r)av(e) (port)able.
fn score_name(folded: &[u8], original: &[u8], needles: &[Needle]) -> Option<i32> {
    let starts_a_word = |first: u8| {
        (0..folded.len()).any(|i| {
            let camel = || {
                original.len() == folded.len()
                    && original[i].is_ascii_uppercase()
                    && original[i - 1].is_ascii_lowercase()
            };
            folded[i] == first && (i == 0 || !folded[i - 1].is_ascii_alphanumeric() || camel())
        })
    };
    let fits = |n: &Needle| {
        memchr::memmem::find(folded, &n.text).is_some()
            || n.text.first().is_some_and(|c| starts_a_word(*c))
            || pinyin::find(folded, original, &n.text).is_some()
    };
    needles.iter().all(fits).then(|| matcher::score_terms(folded, original, needles)).flatten()
}

/// What a remembered item is now, if its path has another id or none. The path comes first: many programs
/// save by renaming the old file and writing a new one. But only on the same volume, because another stick
/// can have the same letter. Then the id, which stays when the item is renamed or the letter changes.
fn current(e: &UsageEntry, at_path: Option<Hit>, by_id: impl FnOnce() -> Option<Hit>) -> Option<Hit> {
    let same = at_path.filter(|h| h.is_dir() == e.is_dir && h.id.volume == e.id.volume);
    // The bin is only in the index if the user took it off the exclusions.
    let kept = |h: &Hit| !h.path.to_lowercase().contains(r":\$recycle.bin\");
    same.or_else(|| by_id().filter(kept))
}

/// Tagged items that are looked for by their path in one search.
const LOCATE_MAX: usize = 500;
const BASKETS_FILE: &str = "baskets.json";

/// Attributes of a folder that is never indexed as a visited folder.
const ATTR_HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;

/// The drive of Windows. C: is only the answer when Windows does not give one.
fn system_drive() -> String {
    sys::system_drive().unwrap_or_else(|| "C:".into())
}

/// `wants` with the Windows drive given, so that tests do not depend on the machine.
fn wants_on(settings: &Settings, info: &VolumeInfo, extra: bool, system: &str) -> bool {
    match settings.index.volumes.iter().find(|v| v.key == info.key) {
        Some(v) => v.enabled,
        None if extra => true,
        None if info.is_drive() && info.root.eq_ignore_ascii_case(system) => settings.index.system_drive,
        None => !info.network && (!info.removable || settings.index.removable_allowed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use launcher_core::settings::VisitedFolder;
    use search_core::{flags, RecordRef};

    fn found(path: &str, volume: u64, file: u64, flags: u8) -> Hit {
        Hit {
            record: RecordRef { generation: 1, slot: 0, index: 0 },
            id: StableId { volume, file },
            path: path.into(),
            path_wide: path.encode_utf16().collect(),
            name_start: 3,
            flags,
            hidden: false,
            size: None,
            modified: None,
            score: 0,
        }
    }

    fn favorite(path: &str, is_dir: bool) -> UsageEntry {
        let mut usage = search_core::usage::UsageStore::new();
        usage.set_favorite(StableId { volume: 1, file: 7 }, path, is_dir, true);
        usage.favorites()[0].clone()
    }

    #[test]
    fn a_favorite_stays_with_the_saved_file_not_its_backup() {
        let e = favorite(r"E:\plan.txt", false);
        let saved = found(r"E:\plan.txt", 1, 8, 0);
        let backup = || Some(found(r"E:\plan.bak", 1, 7, 0));
        assert_eq!(current(&e, Some(saved.clone()), backup), Some(saved));
    }

    #[test]
    fn a_favorite_is_not_taken_over_by_another_stick() {
        let e = favorite(r"E:\photos", true);
        let other = found(r"E:\photos", 2, 7, flags::DIR);
        // Its own volume is not loaded, so nothing is known and nothing is written.
        assert_eq!(current(&e, Some(other.clone()), || None), None);
        let own = found(r"F:\photos", 1, 7, flags::DIR);
        assert_eq!(current(&e, Some(other), || Some(own.clone())), Some(own));
    }

    #[test]
    fn a_renamed_favorite_is_found_by_its_id() {
        let e = favorite(r"E:\photos", true);
        let renamed = found(r"E:\pictures", 1, 7, flags::DIR);
        assert_eq!(current(&e, None, || Some(renamed.clone())), Some(renamed.clone()));
        let file = found(r"E:\photos", 1, 9, 0);
        assert_eq!(current(&e, Some(file), || Some(renamed.clone())), Some(renamed), "a file is no folder");
        assert_eq!(current(&e, None, || Some(found(r"E:\$Recycle.Bin\S-1\$R1", 1, 7, flags::DIR))), None);
    }

    #[test]
    fn app_abbreviations() {
        let matches = |name: &str, typed: &str| {
            score_name(text::fold(name).as_bytes(), name.as_bytes(), &[Needle::new(typed)]).is_some()
        };
        assert!(matches("Visual Studio Code", "vsc"));
        assert!(matches("Google Chrome", "chrm"));
        assert!(matches("PowerPoint", "ppt"));
        assert!(matches("LibreOffice Writer", "office"));
        assert!(!matches("Brave Portable", "report"));
        assert!(matches("微信", "weixin") && matches("微信", "wx"));
    }

    fn folder(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fynder-core-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp folder");
        dir
    }

    /// No volumes are mounted and nothing is shown: that needs `spawn_maintenance` and the windows.
    fn core(dir: &Path) -> Arc<Core> {
        Core::start(dir.to_path_buf(), Arc::new(|_| {})).expect("core")
    }

    fn lock(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(path).expect("locked")
    }

    #[test]
    fn a_file_that_is_briefly_held_is_read_after_a_retry() {
        let dir = folder("retry");
        let path = dir.join("history.json");
        std::fs::write(&path, "{}").expect("written");
        let held = lock(&path);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            drop(held);
        });
        let (history, note) = retrying(|| history::load_history(&path, true));
        release.join().expect("released");
        assert!(matches!(note, LoadNote::Loaded { .. }) && !history.unread);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn automatic_updates_are_off_when_the_settings_can_not_be_trusted() {
        let dir = folder("updates");
        let path = dir.join("settings.json");
        assert!(load_settings(&path).0.updates.automatic, "no file yet");
        std::fs::write(&path, "{}").expect("written");
        let held = lock(&path);
        assert!(!load_settings(&path).0.updates.automatic, "held by another program");
        drop(held);
        std::fs::write(&path, "{ damaged").expect("written");
        assert!(!load_settings(&path).0.updates.automatic, "set aside");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unreadable_history_is_left_as_it_is() {
        let dir = folder("unread");
        let path = dir.join("history.json");
        let stored = r#"{"version":1,"queries":{"queries":["kept"]}}"#;
        std::fs::write(&path, stored).expect("written");
        let held = lock(&path);
        let core = core(&dir);
        drop(held);
        core.history_dirty.store(true, Relaxed);
        assert!(!core.clear_history());
        core.shutdown();
        assert_eq!(std::fs::read_to_string(&path).expect("read"), stored);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clearing_says_whether_it_worked() {
        let dir = folder("clear");
        let core = core(&dir);
        assert!(core.clear_history());
        // A folder in the place of the file can not be replaced.
        let path = dir.join("history.json");
        std::fs::remove_file(&path).expect("removed");
        std::fs::create_dir(&path).expect("in the way");
        assert!(!core.clear_history());
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn quitting_writes_settings_that_are_still_pending() {
        let dir = folder("pending");
        let core = core(&dir);
        let path = dir.join("settings.json");
        // As if the thread that saves had not run yet, while another save holds the lock.
        let mut next = (*core.settings()).clone();
        next.general.max_rows = 11;
        *core.settings.write() = Arc::new(next);
        core.settings_dirty.store(true, Relaxed);
        let running = core.save_lock.lock();
        let quitting = {
            let core = core.clone();
            std::thread::spawn(move || core.shutdown())
        };
        std::thread::sleep(Duration::from_millis(200));
        assert!(!quitting.is_finished(), "waits for the running save");
        drop(running);
        quitting.join().expect("shut down");
        assert_eq!(Settings::load(&path).0.general.max_rows, 11);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_late_thread_applies_the_newest_settings() {
        let dir = folder("order");
        let core = core(&dir);
        let set = |rows| {
            let mut next = (*core.settings()).clone();
            next.general.max_rows = rows;
            *core.settings.write() = Arc::new(next);
        };
        set(5);
        set(9);
        // The thread of the first change, running after the second one.
        core.apply_in_order(|now| assert_eq!(now.general.max_rows, 9));
        core.apply_in_order(|_| assert!(core.apply_lock.try_lock().is_none(), "one at a time"));
        core.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    fn drive(root: &str, key: u64) -> VolumeInfo {
        VolumeInfo {
            key,
            root: root.into(),
            root_id: 0,
            label: String::new(),
            file_system: "NTFS".into(),
            removable: false,
            network: false,
        }
    }

    #[test]
    fn the_system_drive_is_not_indexed_by_default_and_other_fixed_drives_are() {
        let s = Settings::default();
        assert!(!wants_on(&s, &drive("C:", 1), false, "C:"), "system drive off");
        assert!(wants_on(&s, &drive("D:", 2), false, "C:"), "other fixed drive on");
        assert!(wants_on(&s, &drive("E:", 3), false, "C:"));
        // The drive of Windows is found by its letter, whatever the letter is.
        assert!(!wants_on(&s, &drive("D:", 2), false, "D:"));
        assert!(wants_on(&s, &drive("C:", 1), false, "D:"));
    }

    #[test]
    fn switching_the_system_drive_on_is_one_setting() {
        let mut s = Settings::default();
        s.index.system_drive = true;
        assert!(wants_on(&s, &drive("C:", 1), false, "C:"));
        assert!(wants_on(&s, &drive("D:", 2), false, "C:"));
    }

    #[test]
    fn an_explicit_entry_wins_over_the_default_of_the_system_drive() {
        let mut s = Settings::default();
        s.index.volumes = vec![VolumeSetting { key: 1, enabled: true, paused: false }];
        assert!(wants_on(&s, &drive("C:", 1), false, "C:"), "a switch the user turned on is kept");
        s.index.system_drive = true;
        s.index.volumes = vec![VolumeSetting { key: 1, enabled: false, paused: false }];
        assert!(!wants_on(&s, &drive("C:", 1), false, "C:"), "switched off stays off");
        s.index.volumes = vec![VolumeSetting { key: 2, enabled: false, paused: false }];
        assert!(!wants_on(&s, &drive("D:", 2), false, "C:"));
    }

    #[test]
    fn removable_and_network_drives_keep_their_own_rules() {
        let mut s = Settings::default();
        let mut usb = drive("F:", 4);
        usb.removable = true;
        assert!(!wants_on(&s, &usb, false, "C:"));
        s.index.removable_allowed = true;
        assert!(wants_on(&s, &usb, false, "C:"));
        let mut share = drive(r"\\nas\media", 5);
        share.network = true;
        assert!(!wants_on(&Settings::default(), &share, false, "C:"));
    }

    #[test]
    fn a_folder_on_the_system_drive_is_still_an_extra_folder() {
        let s = Settings::default();
        assert!(wants_on(&s, &drive(r"C:\Projects", 6), true, "C:"));
        assert!(!wants_on(&s, &drive("C:", 1), false, "C:"));
    }

    #[test]
    fn personal_folders_are_all_on_by_default_and_each_can_be_unticked() {
        let mut p = PersonalFolders::default();
        assert_eq!(personal_kinds(&p).len(), 6);
        assert!(personal_kinds(&p).contains(&KnownFolder::Downloads));
        p.desktop = false;
        p.videos = false;
        assert_eq!(
            personal_kinds(&p),
            [KnownFolder::Downloads, KnownFolder::Documents, KnownFolder::Pictures, KnownFolder::Music]
        );
        let none = PersonalFolders {
            downloads: false,
            desktop: false,
            documents: false,
            pictures: false,
            music: false,
            videos: false,
        };
        assert!(personal_kinds(&none).is_empty());
    }

    #[test]
    fn a_folder_inside_another_indexed_folder_is_not_indexed_twice() {
        let roots = vec![r"D:\Work".to_string(), r"E:\Other".to_string()];
        assert!(inside_other(r"d:\work\Docs", &roots));
        assert!(!inside_other(r"D:\Work", &roots), "a folder is not inside itself");
        assert!(!inside_other(r"D:\Workshop", &roots), "a longer name is a sibling");
        assert!(!inside_other(r"C:\Users\me\Documents", &roots));
    }

    #[test]
    fn personal_and_visited_folders_have_no_row_of_their_own_unless_listed() {
        let mut s = Settings::default();
        let personal = vec![r"C:\Users\me\Documents".to_string()];
        assert!(hidden_row_in(&s, r"c:\users\me\documents\", &personal));
        assert!(!hidden_row_in(&s, r"C:\Users\me\Music", &personal));
        s.index.visited = vec![VisitedFolder { path: r"D:\Work".into(), last_visit: 1 }];
        assert!(hidden_row_in(&s, r"D:\Work", &personal));
        s.index.extra_folders = vec![r"C:\Users\me\Documents".into()];
        assert!(!hidden_row_in(&s, r"C:\Users\me\Documents", &personal), "listed by the user keeps its row");
    }

    #[test]
    fn a_folder_inside_a_hidden_one_counts_as_hidden() {
        let dir = std::env::temp_dir().join(format!("fynder-hidden-{}", std::process::id()));
        let inner = dir.join("secret").join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let above = in_hidden(dir.to_str().unwrap());
        std::process::Command::new("attrib").arg("+h").arg(dir.join("secret")).status().unwrap();
        let inside = in_hidden(inner.to_str().unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(inside);
        // The folder for temporary files lies in AppData, which is hidden for most users.
        assert_eq!(above, in_hidden(std::env::temp_dir().to_str().unwrap()));
        assert!(!in_hidden(&format!("{}\\", system_drive())), "a drive");
    }

    #[test]
    fn only_folders_that_nothing_wants_lose_their_index() {
        let mut s = Settings::default();
        s.index.visited = vec![VisitedFolder { path: r"D:\Work".into(), last_visit: 1 }];
        s.index.extra_folders = vec![r"D:\Extra".into()];
        assert_eq!(dropped(r"d:\work\", &s), None);
        assert_eq!(dropped(r"D:\extra", &s), None);
        assert!(dropped(r"D:\Gone", &s).is_some());
        assert_eq!(dropped(r"D:\Gone", &s), dropped(r"d:\gone", &s), "the case does not matter");
    }

    #[test]
    fn drives_checked_by_another_version_are_checked_again() {
        let check = Check { done: vec![7, 9], asked: vec![1] };
        assert_eq!(Check::of(&check.to_text()).done, [7, 9]);
        for old in ["", "0.0.1", "0.0.1\n7\n9"] {
            assert!(Check::of(old).done.is_empty());
        }
    }

    #[test]
    fn a_stopped_drive_gets_no_visited_folders() {
        let drives = [drive("C:", 1), drive("D:", 2), drive("E:", 3)];
        let mut s = Settings::default();
        let set = |key, enabled, paused| VolumeSetting { key, enabled, paused };
        s.index.volumes = vec![set(2, false, false), set(3, true, true)];
        assert_eq!(stopped(&s, drives.iter(), false), ["D:"], "C: was never on, which is another thing");
        assert_eq!(stopped(&s, drives.iter(), true), ["D:", "E:"]);
        s.index.visited =
            [r"C:\Tools", r"D:\Work"].map(|path| VisitedFolder { path: path.into(), last_visit: 1 }).to_vec();
        if places().is_some() {
            assert_eq!(visited_wanted(&s, &["D:".into()]), [r"C:\Tools"]);
        }
    }

    #[test]
    fn visited_folders_are_off_while_history_is_off() {
        let mut s = Settings::default();
        assert!(s.index.visited_folders);
        s.index.visited = vec![VisitedFolder { path: r"D:\Work".into(), last_visit: 1 }];
        assert!(!visited_wanted(&s, &[]).is_empty() || places().is_none(), "on with history");
        s.privacy.history_enabled = false;
        s.validate();
        assert!(s.index.visited.is_empty(), "no visited folders while history is off");
        assert!(visited_wanted(&s, &[]).is_empty());
    }
}
