//! What the launcher and the Explorer bar show for a text: files from the index, apps, commands, web
//! keywords and the calculator. Runs on one worker thread; a new request cancels the previous one.
use index_engine::{Hidden, Missing, ScopeStatus, SearchOptions, NEAR_BONUS};
use launcher_core::commands::{self, CommandError, CommandId, CommandScope, BUILTINS};
use launcher_core::compose::{compose, compose_blank, Candidates, LauncherItem, Limits, Source};
use launcher_core::settings::Settings;
use launcher_core::{calc, web};
use parking_lot::{Condvar, Mutex};
use search_core::cancel::CancelSource;
use search_core::matcher::{score_terms, Needle};
use search_core::parser::{parse, ParseContext};
use search_core::query::{Query, Scope, TermKind};
use search_core::usage::UsageEntry;
use search_core::{text, CancelToken, Hit, RecordRef, StableId};
use std::collections::HashSet;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows_platform::events::{TypeHost, TypeTarget};
use windows_platform::explorer::dialogs;
use windows_platform::fs::volumes::is_fixed_drive;
use windows_platform::sys;

use crate::core::Core;
use crate::format;
use crate::item::{Item, Kind, APP_VOLUME};
use crate::places;

/// Rows handed to the launcher; the list scrolls.
const MAX_ITEMS: usize = 50;
const PER_SOURCE: usize = 8;
/// Rows from other places below the results of the chosen folder or drive.
const MAX_ELSEWHERE: usize = 10;
/// Headings of what is not quite what was asked for.
const SIMILAR: &str = "Similar names";
const ELSEWHERE: &str = "Everywhere else";
const WEB: &str = "On the web";
/// How long the results of this folder wait for those of the other places. Everything in one go looks
/// calmer, but nobody waits for a sleeping disk.
const TOGETHER: Duration = Duration::from_millis(40);
/// How long the first results of the bar wait for Explorer to say which folder it shows. Those of the
/// launcher do not wait at all.
const FOLDER_WAIT: Duration = Duration::from_millis(40);
/// A window that has not answered by then counts as one without a folder.
const FOLDER_GIVE_UP: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Launcher,
    Bar,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub surface: Surface,
    pub seq: u64,
    pub text: String,
    /// Look through favorites, drives and recent folders instead of the index.
    pub places: bool,
    /// Search only below this folder or drive (`E:`).
    pub scope: Option<String>,
    /// The Explorer window, dialog or desktop behind the search.
    pub host: Option<TypeTarget>,
    /// Folder shown by `host`; looked up here when it is not known yet.
    pub folder: Option<String>,
    /// Rows that are visible at once.
    pub rows: usize,
    /// Hidden items as well: Ctrl+H.
    pub hidden: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Message {
    pub title: String,
    pub detail: String,
    pub warning: bool,
    /// What a button below it does.
    pub fix: Fix,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Fix {
    #[default]
    None,
    /// The page of the settings where drives and folders are chosen.
    Indexing,
    /// Read this folder from the disk again.
    Read(String),
    /// Empty the basket, after a question.
    Empty,
    /// Nothing was asked for: what works without typing is offered.
    Start,
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub surface: Surface,
    pub seq: u64,
    pub items: Vec<Item>,
    /// Why there is nothing, or a remark about the query.
    pub message: Message,
    pub folder: Option<String>,
    /// False: Explorer has not answered yet, and another reply follows.
    pub folder_known: bool,
    /// Hidden items match as well and are not among `items`.
    pub has_hidden: bool,
}

/// Items, a remark, and whether hidden items match as well.
type Outcome = (Vec<Item>, Message, bool);

/// The items so far, while the search goes on in other places.
type Early<'a> = &'a dyn Fn(Vec<Item>);

#[derive(Default)]
struct Slot {
    next: Option<(Request, CancelToken)>,
    stop: bool,
}

/// A question to Explorer that is under way. Kept from one key to the next, so that a window that does
/// not answer is not asked over and over.
struct Lookup {
    host: TypeTarget,
    since: Instant,
    answer: mpsc::Receiver<Option<String>>,
}

impl Lookup {
    fn start(core: &Arc<Core>, host: TypeTarget) -> Lookup {
        let (done, answer) = mpsc::sync_channel(1);
        let own = core.clone();
        core.run("folder", move || {
            let _ = done.send(host_folder(&own, host));
        });
        Lookup { host, since: Instant::now(), answer }
    }

    /// The question under way if it is still good, or a new one. One that is not answered yet stays: a
    /// window that hangs must not collect a waiting thread per key.
    fn reuse(old: Option<Lookup>, core: &Arc<Core>, host: TypeTarget) -> Lookup {
        old.filter(|l| l.host == host)
            .filter(|l| l.since.elapsed() < Duration::from_millis(500) || l.wait(Duration::ZERO).is_none())
            .unwrap_or_else(|| Lookup::start(core, host))
    }

    /// `None`: not yet.
    fn wait(&self, patience: Duration) -> Option<Option<String>> {
        match self.answer.recv_timeout(patience) {
            Ok(folder) => Some(folder),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(None),
        }
    }
}

pub struct Searcher {
    slot: Arc<(Mutex<Slot>, Condvar)>,
    source: CancelSource,
}

impl Searcher {
    pub fn new(core: Arc<Core>, deliver: impl Fn(Reply) + Send + 'static) -> std::io::Result<Searcher> {
        let slot = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let inbox = slot.clone();
        let mut lookup: Option<Lookup> = None;
        std::thread::Builder::new().name("queries".into()).spawn(move || loop {
            let (mut request, cancel) = {
                let mut slot = inbox.0.lock();
                loop {
                    if slot.stop {
                        return;
                    }
                    match slot.next.take() {
                        Some(next) => break next,
                        None => inbox.1.wait(&mut slot),
                    }
                }
            };
            let send = |reply| {
                if !cancel.is_cancelled() {
                    deliver(reply);
                }
            };
            if let (None, Some(host)) = (&request.folder, request.host) {
                let asked = Lookup::reuse(lookup.take(), &core, host);
                let patience = if request.surface == Surface::Bar { FOLDER_WAIT } else { Duration::ZERO };
                let mut folder = asked.wait(patience);
                if folder.is_none() {
                    let soon = answer(&core, &request, false, &cancel, &send);
                    send(soon.clone());
                    while folder.is_none() && !cancel.is_cancelled() && asked.since.elapsed() < FOLDER_GIVE_UP
                    {
                        folder = asked.wait(Duration::from_millis(5));
                    }
                    if !matches!(folder, Some(Some(_))) {
                        send(Reply { folder_known: true, ..soon });
                        lookup = folder.is_none().then_some(asked);
                        continue;
                    }
                }
                request.folder = folder.flatten();
            }
            send(answer(&core, &request, true, &cancel, &send));
        })?;
        Ok(Searcher { slot, source: CancelSource::default() })
    }

    pub fn submit(&self, request: Request) {
        let mut slot = self.slot.0.lock();
        slot.next = Some((request, self.source.next()));
        self.slot.1.notify_one();
    }
}

impl Drop for Searcher {
    fn drop(&mut self) {
        self.source.next();
        self.slot.0.lock().stop = true;
        self.slot.1.notify_one();
    }
}

/// Everything the parser needs from the settings and the clock.
pub fn parse_context(settings: &Settings) -> ParseContext {
    let now = format::now();
    ParseContext {
        custom_filters: settings.search.custom_filters.clone(),
        now,
        utc_offset: sys::utc_offset(now),
    }
}

/// `E:` or a folder. A scope typed by the user wins.
pub fn apply_scope(query: &mut Query, scope: &str) {
    if query.scope == Scope::Global {
        query.scope = match scope.trim_end_matches('\\').as_bytes() {
            [letter, b':'] => Scope::Drive(letter.to_ascii_uppercase() as char),
            _ => Scope::Dir(scope.trim_end_matches('\\').to_string()),
        };
    }
}

/// `folder_known`: `request.folder` is what Explorer said.
fn answer(
    core: &Core,
    request: &Request,
    folder_known: bool,
    cancel: &CancelToken,
    send: &dyn Fn(Reply),
) -> Reply {
    let settings = with_hidden(core.settings(), request.hidden);
    let favorites: HashSet<StableId> =
        core.with_history(|h| h.usage.favorites().iter().map(|e| e.id).collect());
    let reply = |(mut items, message, has_hidden): Outcome| {
        for item in items.iter_mut().filter(|i| i.section != places::FAVORITES) {
            item.favorite = item.id().is_some_and(|id| favorites.contains(&id));
        }
        let folder = request.folder.clone();
        Reply { surface: request.surface, seq: request.seq, items, message, folder, folder_known, has_hidden }
    };
    let early = |items| send(reply((items, Message::default(), false)));
    reply(match request.surface {
        _ if request.places => {
            let (items, message) = places::list(core, request);
            (items, message, false)
        }
        Surface::Launcher => launcher(core, &settings, request, cancel, &early),
        Surface::Bar => bar(core, &settings, request, cancel, &early),
    })
}

/// The settings for a search that shows hidden items this once.
pub fn with_hidden(settings: Arc<Settings>, hidden: bool) -> Arc<Settings> {
    if !hidden || settings.search.show_hidden {
        return settings;
    }
    let mut shown = (*settings).clone();
    shown.search.show_hidden = true;
    Arc::new(shown)
}

pub fn host_folder(core: &Core, host: TypeTarget) -> Option<String> {
    match host.host {
        TypeHost::Explorer => core.explorer.active_folder(host.top).ok().flatten(),
        TypeHost::Desktop => sys::desktop_folder(),
        TypeHost::FileDialog => dialogs::current_folder(host.top),
    }
}

fn message(title: impl Into<String>, detail: impl Into<String>) -> Message {
    Message { title: title.into(), detail: detail.into(), ..Default::default() }
}

/// The entries that `recent:`, `fav:` and `tag:` leave over. `None`: all.
fn only(core: &Core, query: &Query) -> Option<Vec<StableId>> {
    let tagged = query.filters.tags.as_ref().map(|tags| core.tagged(tags));
    let marked = core.with_history(|h| {
        let mut only = None;
        if query.filters.recent {
            only = Some(h.usage.recent(usize::MAX, 0).iter().map(|e| e.id).collect::<Vec<_>>());
        }
        if query.filters.favorite {
            let favorites = h.usage.favorites();
            only = Some(match only {
                Some(ids) => ids.into_iter().filter(|id| favorites.iter().any(|f| f.id == *id)).collect(),
                None => favorites.iter().map(|e| e.id).collect(),
            });
        }
        only
    });
    match (marked, tagged) {
        (Some(marked), Some(tagged)) => Some(marked.into_iter().filter(|id| tagged.contains(id)).collect()),
        (marked, tagged) => marked.or(tagged),
    }
}

/// Options for a relevance search with the user's switches and history.
pub fn options(core: &Core, settings: &Settings, query: &Query, typed: &str, limit: usize) -> SearchOptions {
    let only = only(core, query);
    let boosts = core.with_history(|h| h.usage.boosts(&text::fold(typed.trim()), format::now()));
    SearchOptions {
        limit,
        boosts,
        only,
        fuzzy: settings.search.fuzzy,
        hidden: if settings.search.show_hidden { Hidden::All } else { Hidden::None },
        // `video:` alone means the last ones.
        newest: query.terms.is_empty(),
        ..Default::default()
    }
}

struct Files {
    hits: Vec<Hit>,
    status: ScopeStatus,
    /// Nothing matched, these names are only similar.
    similar: bool,
    /// Hidden items match as well.
    has_hidden: bool,
}

impl Files {
    /// Heading of these results: `usual`, unless they are not quite what was asked for.
    fn section(&self, usual: &'static str) -> &'static str {
        match self {
            Files { similar: true, .. } => SIMILAR,
            _ => usual,
        }
    }
}

/// How far a search may go when names do not match exactly.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Exact,
    /// Also abbreviations.
    Loose,
    /// If no name has the words: names with a typing error in between, or only some of the words.
    Similar,
}

/// Indexed folders whose drive is not indexed, such as Downloads. The index knows what is in them, but
/// nobody above them lists the folder itself.
fn folder_roots(core: &Core, query: &Query) -> Vec<Hit> {
    let scope = match &query.scope {
        Scope::Global => None,
        Scope::Drive(letter) => Some(format!("{letter}:").to_lowercase()),
        Scope::Dir(dir) => Some(dir.to_lowercase()),
    };
    let f = &query.filters;
    let named = query.terms.iter().all(|t| matches!(t.kind, TermKind::Plain | TermKind::Phrase));
    let marked = f.app
        || f.hidden
        || f.recent
        || f.favorite
        || f.tags.is_some()
        || f.size.is_some()
        || f.modified.is_some();
    if !named || marked || f.dirs == Some(false) || !f.exts.is_empty() || !query.negatives.is_empty() {
        return Vec::new();
    }
    if !query.within.is_empty() || (query.terms.is_empty() && scope.is_none()) {
        return Vec::new();
    }
    let needles: Vec<Needle> = query.terms.iter().map(|t| Needle::new(&t.text)).collect();
    let root = |m: crate::core::Mounted| {
        let path = m.info.root.trim_end_matches('\\').to_string();
        let (parent, name) = path.rsplit_once('\\')?;
        if m.slot.is_none() || m.info.is_drive() || path.starts_with(r"\\") {
            return None;
        }
        let above = parent.to_lowercase();
        let near = scope.as_ref() == Some(&above);
        let inside = |s: &String| above == *s || above.starts_with(&format!("{s}\\"));
        if !scope.as_ref().is_none_or(inside) {
            return None;
        }
        let score = score_terms(text::fold(name).as_bytes(), name.as_bytes(), &needles)?;
        let known = core.engine.lookup(&path)?;
        let score = score + if near { NEAR_BONUS } else { 0 };
        let (name_start, path_wide) = (parent.len() + 1, path.encode_utf16().collect());
        Some(Hit {
            flags: known.flags | search_core::flags::DIR,
            hidden: false,
            path,
            path_wide,
            name_start,
            score,
            ..known
        })
    };
    core.volumes().into_iter().filter_map(root).collect()
}

fn files(
    core: &Core,
    settings: &Settings,
    query: &Query,
    typed: &str,
    limit: usize,
    reach: Reach,
    cancel: &CancelToken,
) -> Files {
    let browsing = query.terms.is_empty()
        && query.negatives.is_empty()
        && query.filters.is_empty()
        && query.within.is_empty();
    // A folder and nothing else: show what is in it, not its whole tree.
    if browsing {
        let folder = match &query.scope {
            Scope::Dir(dir) => Some(dir.clone()),
            Scope::Drive(letter) => Some(format!("{letter}:")),
            Scope::Global => None,
        };
        if let Some(folder) = folder {
            let mut hits = core.engine.list_folder(&folder, 200);
            let mut roots = folder_roots(core, query);
            roots.retain(|r| !hits.iter().any(|h| h.id == r.id));
            hits.extend(roots);
            let known = !hits.is_empty() || core.engine.lookup(&folder).is_some();
            let all = hits.len();
            if !settings.search.show_hidden {
                hits.retain(|h| h.flags & (search_core::flags::HIDDEN | search_core::flags::SYSTEM) == 0);
            }
            let has_hidden = hits.len() < all;
            let status = if known { ScopeStatus::Ok } else { ScopeStatus::NotIndexed };
            return Files { hits, status, similar: false, has_hidden };
        }
    }
    let mut options = options(core, settings, query, typed, limit);
    options.loose = options.fuzzy && reach == Reach::Similar;
    options.fuzzy &= reach != Reach::Exact;
    let found = core.engine.search(query, &options, cancel);
    let mut hits = core.engine.resolve_all(&found.hits);
    let roots = folder_roots(core, query);
    // A real match goes before similar names.
    let more = !roots.is_empty();
    let similar = found.loose && !more;
    if found.loose && more {
        hits.clear();
    }
    hits.extend(roots);
    // What lies in a folder that is in use matters more than its namesakes elsewhere.
    let nearby = core.with_history(|h| h.usage.nearby(format::now()));
    if !nearby.is_empty() || more {
        for h in &mut hits {
            let parent = text::fold(h.parent().trim_end_matches('\\'));
            h.score += nearby.get(&parent).copied().unwrap_or(0);
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
    }
    Files { hits, status: found.scope, similar, has_hidden: found.has_hidden }
}

/// `RecordRef::slot` of what was read from the disk and is not in the index.
const FROM_DISK: u16 = u16::MAX;

/// What lies directly in a folder that the index does not know, by name. The user sees these files in
/// the window, so they are found. Only on built-in disks, and never for long.
/// `has_hidden` is set if hidden ones match.
fn on_disk(folder: &str, query: &Query, hidden: bool, has_hidden: &mut bool) -> Vec<Hit> {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    const MOST: usize = 5_000;
    const PATIENCE: Duration = Duration::from_millis(100);
    let plain = query.filters.is_empty() && query.negatives.is_empty() && query.within.is_empty();
    let named = query.terms.iter().all(|t| matches!(t.kind, TermKind::Plain | TermKind::Phrase));
    let Some(letter) = drive_of(folder).filter(|_| plain && named && !query.terms.is_empty()) else {
        return Vec::new();
    };
    if !is_fixed_drive(&format!("{letter}:")) {
        return Vec::new();
    }
    let needles: Vec<Needle> = query.terms.iter().map(|t| Needle::new(&t.text)).collect();
    let root = format!("{}\\", folder.trim_end_matches('\\'));
    let Ok(entries) = std::fs::read_dir(&root) else { return Vec::new() };
    let started = Instant::now();
    let mut hits = Vec::new();
    for entry in entries.take(MOST).take_while(|_| started.elapsed() < PATIENCE).flatten() {
        let name = entry.file_name();
        let shown = name.to_string_lossy();
        let Some(score) = score_terms(text::fold(&shown).as_bytes(), shown.as_bytes(), &needles) else {
            continue;
        };
        // Comes with the listing: no file is opened.
        let Ok(meta) = entry.metadata() else { continue };
        let attributes = meta.file_attributes();
        if attributes & (0x2 | 0x4) != 0 {
            *has_hidden = true;
            if !hidden {
                continue;
            }
        }
        hits.push(Hit {
            record: RecordRef { generation: 0, slot: FROM_DISK, index: hits.len() as u32 },
            id: StableId { volume: 0, file: hits.len() as u64 },
            path: format!("{root}{shown}"),
            path_wide: root.encode_utf16().chain(name.encode_wide()).collect(),
            name_start: root.len(),
            flags: if meta.is_dir() { search_core::flags::DIR } else { 0 },
            hidden: false,
            size: None,
            modified: None,
            score,
        });
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.score));
    hits
}

/// `E:` and nothing else.
fn only_a_drive(query: &Query) -> Option<char> {
    let Scope::Drive(letter) = query.scope else { return None };
    let rest = !query.terms.is_empty()
        || !query.negatives.is_empty()
        || !query.filters.is_empty()
        || !query.within.is_empty();
    (!rest).then_some(letter)
}

/// Commands that do something in a folder: they also work in the one chosen with Tab.
fn works_in_folder(id: CommandId) -> bool {
    use CommandId::*;
    matches!(id, ParentFolder | Mkdir | Touch | Cmd | CmdAdmin | PowerShell | PowerShellAdmin | Terminal)
}

/// Why an item that is there is not in the results. `None`: it is indexed.
fn why_missing(core: &Core, path: &str) -> Option<Message> {
    let folder = |p: &str| format!("“{}”", format::folder_name(p));
    let settings = |m: Message| Message { fix: Fix::Indexing, ..m };
    Some(match core.engine.missing(path)? {
        Missing::Drive => {
            let drive = path.get(..2).unwrap_or(path);
            settings(message(
                format!("{drive} is not searched here"),
                format!("“{path}” is there, but its drive or folder is not chosen for the index."),
            ))
        }
        Missing::NotYet => message("Nothing yet", "The index of this drive is still being built."),
        Missing::LeftOut(p) => settings(message(
            format!("{} is left out", folder(&p)),
            format!("{p} is among the folders that are not indexed."),
        )),
        Missing::Closed(p) => settings(message(
            format!("Only the name of {} is indexed", folder(&p)),
            format!(
                "What is in {p} belongs to a program or was made by one. Turn off “Skip clutter” to list it."
            ),
        )),
        Missing::Unread => {
            let parent = path.trim_end_matches('\\').rsplit_once('\\').map_or(path, |p| p.0);
            // Up to a folder that the index knows.
            let mut known = parent;
            while core.engine.missing(known).is_some() {
                match known.rsplit_once('\\') {
                    Some((above, _)) => known = above,
                    None => break,
                }
            }
            Message {
                fix: Fix::Read(known.to_string()),
                ..message("It is there, but not in the index yet", format!("{known} has to be read again."))
            }
        }
    })
}

/// A path on a drive that exists. Looks at the disk.
fn existing(text: &str) -> Option<String> {
    let path = text.trim().trim_matches('"').trim_end_matches('\\').replace('/', "\\");
    let on_a_drive = matches!(path.as_bytes(), [d, b':', b'\\', _, ..] if d.is_ascii_alphabetic());
    // A network drive that does not answer would hold up the next search.
    let near = on_a_drive && !windows_platform::shell::is_remote(std::path::Path::new(&path));
    (near && std::fs::symlink_metadata(&path).is_ok()).then_some(path)
}

/// `typed`: the whole text, which may be the path of one file.
pub(crate) fn nothing(core: &Core, query: &Query, typed: &str, status: ScopeStatus) -> Message {
    let scanning = core.summary().busy;
    let place = match (&query.scope, status) {
        (Scope::Dir(dir), ScopeStatus::NotIndexed) => existing(dir),
        _ => None,
    };
    if let Some(why) = existing(typed).or(place).and_then(|p| why_missing(core, &p)) {
        return why;
    }
    let place = match &query.scope {
        Scope::Drive(letter) => format!("{letter}:"),
        Scope::Dir(dir) => dir.clone(),
        Scope::Global => "This place".into(),
    };
    match status {
        ScopeStatus::NotIndexed => Message {
            fix: Fix::Indexing,
            ..message(
                format!("{place} is not in the index"),
                "Drives and folders are on the Indexing page of the settings.",
            )
        },
        _ if scanning || status == ScopeStatus::Incomplete => message(
            "Nothing yet",
            "The index is still being built. Results appear as soon as they are known.",
        ),
        // The user may know the file is there.
        _ if query.filters.tags.is_some() => {
            message("No matches", "Nothing found has this tag. Alt+T gives a file or folder its tags.")
        }
        _ => match core.unsearched() {
            Some(drives) if query.scope == Scope::Global => Message {
                fix: Fix::Indexing,
                ..message(
                    "No matches",
                    format!("{drives} is not searched. Turn it on in the settings, under Indexing."),
                )
            },
            _ => message("No matches", "Try fewer letters, or check the spelling."),
        },
    }
}

fn source_item(source: Source, score: i32, item: Item) -> LauncherItem<Item> {
    LauncherItem {
        source,
        title: String::new(),
        subtitle: String::new(),
        score,
        key: item.key(),
        payload: item,
    }
}

fn payloads(items: Vec<LauncherItem<Item>>) -> Vec<Item> {
    items.into_iter().map(|i| i.payload).collect()
}

pub fn builtin(id: CommandId, argument: Option<String>, folder: Option<&str>) -> Item {
    let title = BUILTINS.iter().find(|b| b.id == id).map_or("", |b| b.title);
    let place = folder.map(format::folder_name).unwrap_or("this folder");
    let (name, detail) = match (id, &argument) {
        (CommandId::Mkdir, Some(name)) => (format!("Create folder “{name}”"), format!("In {place}")),
        (CommandId::Touch, Some(name)) => (format!("Create file “{name}”"), format!("In {place}")),
        (CommandId::Mkdir | CommandId::Touch, None) => {
            (title.to_string(), "Type a name after the command".into())
        }
        (CommandId::Cmd | CommandId::PowerShell | CommandId::Terminal, _) => {
            (title.to_string(), folder.map_or("Command".into(), |f| format!("In {f}")))
        }
        _ => (title.to_string(), "Command".into()),
    };
    Item::new(Kind::Builtin { id, argument }, name, detail)
}

fn launcher(core: &Core, s: &Settings, r: &Request, cancel: &CancelToken, early: Early) -> Outcome {
    let typed = r.text.trim();
    if typed.is_empty() && r.scope.is_none() {
        let (items, message) = suggestions(core, s);
        return (items, message, false);
    }
    let mut remark = Message::default();
    let mut exact = Vec::new();
    let mut others = Vec::new();
    let in_folder = r.folder.is_some();
    let disabled = s.disabled_commands();
    let calc = (s.search.calculator && r.scope.is_none()).then(|| calc::evaluate(typed)).flatten().map(|c| {
        let detail = "Enter copies the result";
        source_item(
            Source::Calc,
            0,
            Item::new(Kind::Calc { copy: c.copy_text }, format!("= {}", c.display), detail),
        )
    });
    if r.scope.is_none() {
        match commands::resolve_builtin(typed, in_folder, &disabled) {
            Ok(Some(m)) => {
                exact.push(source_item(Source::Command, 0, builtin(m.id, m.argument, r.folder.as_deref())));
            }
            Ok(None) => {}
            Err(CommandError::BadName(why)) => remark = Message { warning: true, ..message(why, "") },
        }
    } else {
        match commands::resolve_builtin(typed, true, &disabled) {
            Ok(Some(m)) if works_in_folder(m.id) => {
                exact.push(source_item(Source::Command, 0, builtin(m.id, m.argument, r.scope.as_deref())));
            }
            Err(CommandError::BadName(why)) => remark = Message { warning: true, ..message(why, "") },
            _ => {}
        }
    }
    if r.scope.is_none() {
        if let Some(m) = commands::resolve_user(typed, &s.commands.user, in_folder) {
            let item = Item::new(
                Kind::User { command: m.command.clone(), argument: m.argument },
                m.command.title.clone(),
                m.command.template.clone(),
            );
            exact.push(source_item(Source::Command, 0, item));
        }
        if let Some(hit) = web::resolve(typed, &s.web) {
            let item = Item::new(
                Kind::Web { url: hit.url.clone() },
                hit.title,
                format!("Opens {} in your browser", web::host(&hit.url)),
            );
            exact.push(source_item(Source::Web, 0, item));
        }
    }
    let mut query = match parse(typed, &parse_context(s)) {
        Ok(q) => q,
        // Running it anyway would search somewhere else than the user asked.
        Err(e) => {
            let items = payloads(compose(
                Candidates { calc, exact, others },
                Limits { max_total: MAX_ITEMS, per_source: PER_SOURCE },
            ));
            return (items, Message { warning: true, ..message(sentence(&e.0), "") }, false);
        }
    };
    let drive = only_a_drive(&query);
    // The same search without the place that was chosen with Tab.
    let beyond =
        (r.scope.is_some() && query.scope == Scope::Global && !query.terms.is_empty()).then(|| query.clone());
    if let Some(scope) = &r.scope {
        apply_scope(&mut query, scope);
    }
    if let Some(w) = query.warnings.first() {
        remark = Message { warning: true, ..message(sentence(w), "") };
    }
    // Apps and commands have no folder, size or date.
    let plain = query.scope == Scope::Global
        && query.within.is_empty()
        && search_core::Filters { app: false, recent: false, favorite: false, ..query.filters.clone() }
            .is_empty();
    let marked = query.filters.recent || query.filters.favorite || query.filters.tags.is_some();
    let needles: Vec<Needle> = query
        .terms
        .iter()
        .filter(|t| matches!(t.kind, TermKind::Plain | TermKind::Phrase))
        .map(|t| Needle::new(&t.text))
        .collect();
    let named = !needles.is_empty() && needles.len() == query.terms.len();
    if plain && s.search.apps && (named || (query.terms.is_empty() && (query.filters.app || marked))) {
        let only = only(core, &query);
        let boosts = core.with_history(|h| h.usage.boosts(&text::fold(typed), format::now()));
        for app in core.apps().iter() {
            if only.as_ref().is_some_and(|ids| !ids.contains(&app.id)) {
                continue;
            }
            if let Some(score) = Core::score_app(app, &needles) {
                let boost = boosts.iter().find(|(id, _)| *id == app.id).map_or(0, |b| b.1);
                others.push(source_item(
                    Source::App,
                    score + boost,
                    Item::from_app(&app.entry, &query.terms),
                ));
            }
        }
    }
    if plain && named && !query.filters.app && !marked && typed.chars().count() >= 2 {
        for b in BUILTINS {
            let usable =
                !b.takes_name && (in_folder || b.scope == CommandScope::Any) && !disabled.contains(&b.id);
            if !usable {
                continue;
            }
            let title = text::fold(b.title);
            if let Some(score) = score_terms(title.as_bytes(), b.title.as_bytes(), &needles) {
                // Below files and apps that match equally well.
                let mut item = builtin(b.id, None, r.folder.as_deref());
                item.hits = search_core::matcher::highlight(&item.name, &query.terms);
                others.push(source_item(Source::Command, score - 1_500, item));
            }
        }
    }
    let mut status = ScopeStatus::Ok;
    let offline = core.offline_slots();
    // Similar names only instead of an empty list.
    let no_other = exact.is_empty() && others.is_empty() && calc.is_none();
    let nothing_yet = no_other && beyond.is_none();
    let (mut similar, mut has_hidden) = (false, false);
    if !query.filters.app && !query.is_blank() {
        // Similar names here come after what has the real name elsewhere.
        let reach = if nothing_yet { Reach::Similar } else { Reach::Loose };
        let found = files(core, s, &query, typed, MAX_ITEMS, reach, cancel);
        (status, similar, has_hidden) = (found.status, found.similar, found.has_hidden);
        let section = found.section("");
        others.extend(found.hits.iter().map(|h| {
            let item = Item { section, ..Item::found(h, &query.terms, &offline) };
            source_item(Source::File, h.score, item)
        }));
    }
    if plain
        && named
        && s.search.apps
        && s.search.fuzzy
        && !marked
        && nothing_yet
        && (similar || others.is_empty())
    {
        let off_by_one = |app: &&crate::core::App| Core::is_similar_app(app, &needles);
        let apps = core.apps();
        let found: Vec<_> = apps.iter().filter(off_by_one).collect();
        similar |= !found.is_empty();
        others.extend(found.into_iter().map(|app| {
            let item = Item { section: SIMILAR, ..Item::from_app(&app.entry, &[]) };
            source_item(Source::App, i32::MAX / 2, item)
        }));
    }
    let limits = if plain {
        Limits { max_total: MAX_ITEMS, per_source: PER_SOURCE }
    } else {
        Limits { max_total: 200, per_source: 0 }
    };
    let mut items = payloads(compose(Candidates { calc, exact, others }, limits));
    if let Some(letter) = drive {
        items.splice(0..0, places::drive_row(core, letter));
    }
    if let Some(query) = beyond {
        if !items.is_empty() {
            early(items.clone());
        }
        // The search goes on where the user is not.
        let reach = if items.is_empty() { Reach::Similar } else { Reach::Exact };
        let found = files(core, s, &query, typed, MAX_ITEMS, reach, cancel);
        let section = found.section(ELSEWHERE);
        let known: HashSet<StableId> = items.iter().filter_map(Item::id).collect();
        let new = found.hits.iter().filter(|h| !known.contains(&h.id)).take(MAX_ELSEWHERE);
        items.extend(new.map(|h| Item { section, ..Item::found(h, &query.terms, &offline) }));
        has_hidden |= found.has_hidden;
    }
    if items.is_empty() || similar {
        let why = if has_hidden && !s.search.show_hidden {
            message("Only hidden items match", "Press Ctrl+H, or click the eye below.")
        } else {
            nothing(core, &query, typed, status)
        };
        if !remark.warning {
            remark = why;
        }
        // Offer to look elsewhere instead of a dead end.
        if plain && named {
            if let Some(engine) =
                s.web.iter().find(|k| k.enabled && !k.url_template.is_empty() && k.is_usable())
            {
                let url = web::fill_template(&engine.url_template, typed);
                let name = format!("Search {} for “{typed}”", engine.name);
                let detail = format!("No matches on this PC. Opens {} in your browser", web::host(&url));
                let item = Item::new(Kind::Web { url }, name, detail);
                items.push(Item { section: if similar { WEB } else { "" }, ..item });
            }
        }
    }
    (items, remark, has_hidden)
}

/// Parser messages start with a keyword such as `size:`; those stay as typed.
pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if !text.split_whitespace().next().is_some_and(|w| w.contains(':')) => {
            c.to_uppercase().collect::<String>() + chars.as_str()
        }
        _ => text.to_string(),
    }
}

fn history_item(core: &Core, e: &UsageEntry) -> Option<Item> {
    if e.id.volume == APP_VOLUME {
        return core.app_by_id(e.id).map(|app| Item::from_app(&app, &[]));
    }
    // Deleted files drop out as soon as the index knows.
    Some(Item::from_hit(&core.locate(e)?, &[]))
}

fn suggestions(core: &Core, s: &Settings) -> (Vec<Item>, Message) {
    let empty = message(
        "Search everything on this PC",
        "Type part of a name. E: searches one drive, doc: only documents, and 12*7 calculates.",
    );
    if !s.search.suggestions {
        return (Vec::new(), empty);
    }
    let now = format::now();
    let (favorites, recent) = core.with_history(|h| {
        let own = |v: Vec<&UsageEntry>| v.into_iter().cloned().collect::<Vec<_>>();
        (own(h.usage.favorites()), own(h.usage.recent(200, now)))
    });
    let section = |entries: &[UsageEntry], source, title, max: usize, wanted: fn(&UsageEntry) -> bool| {
        entries
            .iter()
            .filter(|e| wanted(e))
            .filter_map(|e| history_item(core, e))
            .take(max)
            .map(|item| source_item(source, 0, Item { section: title, ..item }))
            .collect::<Vec<_>>()
    };
    let is_app = |e: &UsageEntry| e.id.volume == APP_VOLUME;
    let rows = s.general.max_rows as usize;
    const SECTIONS: [&str; 4] = [places::FAVORITES, "Recent files", "Recent folders", "Apps"];
    let mut items = payloads(compose_blank(
        vec![
            section(&favorites, Source::Favorite, SECTIONS[0], rows, |_| true),
            section(&recent, Source::Recent, SECTIONS[1], rows, |e| !e.is_dir && e.id.volume != APP_VOLUME),
            section(&recent, Source::File, SECTIONS[2], rows, |e| e.is_dir),
            section(&recent, Source::App, SECTIONS[3], 5, is_app),
        ],
        Limits { max_total: rows + 8, per_source: 4 },
    ));
    // The second pass of `compose_blank` appends; headings need each group in one piece.
    items.sort_by_key(|i| SECTIONS.iter().position(|t| *t == i.section));
    (items, empty)
}

/// Rows for each section, so that all of them are visible at once: two for every section that has
/// something, and the rest for the first ones.
fn share(rows: usize, found: [usize; 3]) -> [usize; 3] {
    let mut out = found.map(|n| n.min(2));
    let mut left = rows.saturating_sub(out.iter().sum());
    for (out, found) in out.iter_mut().zip(found) {
        let more = (found - *out).min(left);
        *out += more;
        left -= more;
    }
    out
}

fn drive_of(folder: &str) -> Option<char> {
    match folder.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => Some(letter.to_ascii_uppercase() as char),
        _ => None,
    }
}

fn is_on(hit: &Hit, drive: char) -> bool {
    drive_of(&hit.path) == Some(drive)
}

/// Explorer bar. In a folder: what is in it, then the rest of its drive, then the other drives. On
/// the desktop, in This PC and in Home: all drives alike.
///
/// What is in the folder does not wait for the rest: `early` gets it when the others take longer.
fn bar(core: &Core, s: &Settings, r: &Request, cancel: &CancelToken, early: Early) -> Outcome {
    let typed = r.text.trim();
    let place = r.scope.as_deref().or(r.folder.as_deref());
    let mut items = Vec::new();
    // Only commands that belong to a folder, so that a file called "lock" never locks the PC.
    if let Some(folder) = place {
        match commands::resolve_builtin(typed, true, &s.disabled_commands()) {
            Ok(Some(m))
                if m.argument.is_some()
                    || m.id == CommandId::ParentFolder
                    // Chosen with Tab, so it is clear where.
                    || (r.scope.is_some() && works_in_folder(m.id)) =>
            {
                items.push(builtin(m.id, m.argument, Some(folder)));
            }
            Err(CommandError::BadName(why)) => {
                return (items, Message { warning: true, ..message(why, "") }, false)
            }
            _ => {}
        }
    }
    let query = match parse(typed, &parse_context(s)) {
        Ok(q) => q,
        Err(e) => return (items, Message { warning: true, ..message(sentence(&e.0), "") }, false),
    };
    if query.is_blank() && r.scope.is_none() {
        return (items, Message::default(), false);
    }
    let limit = 40.max(r.rows);
    let desktop = r.host.is_some_and(|h| h.host == TypeHost::Desktop);
    // A place in the text wins over the one on screen.
    let folder = place.filter(|_| query.scope == Scope::Global && (r.scope.is_some() || !desktop));
    let drive = folder.and_then(drive_of);
    let scoped = |scope: &str| {
        let mut q = query.clone();
        apply_scope(&mut q, scope);
        q
    };
    let mut status = ScopeStatus::Ok;
    let mut has_hidden = false;
    let mut here = Vec::new();
    if let Some(folder) = folder {
        // Loose matches are only worth the best places when there is nothing else.
        let found = files(core, s, &scoped(folder), typed, limit, Reach::Exact, cancel);
        (here, status, has_hidden) = (found.hits, found.status, found.has_hidden);
        // A closed folder (`node_modules`) is known, what is in it is not.
        let closed = |h: Hit| h.flags & search_core::flags::CLOSED != 0;
        if core.engine.lookup(folder).is_none_or(closed) {
            let mut seen = on_disk(folder, &query, s.search.show_hidden, &mut has_hidden);
            seen.retain(|h| !here.iter().any(|k| k.path.eq_ignore_ascii_case(&h.path)));
            if !seen.is_empty() {
                status = ScopeStatus::Ok;
            }
            here.splice(0..0, seen);
        }
    }
    let offline = core.offline_slots();
    let row = |h: &Hit, section| {
        let mut item = Item { section, ..Item::found(h, &query.terms, &offline) };
        if let (Kind::Path { id, .. }, FROM_DISK) = (&mut item.kind, h.record.slot) {
            *id = None;
        }
        item
    };
    let mut special = "";
    let (mut same_drive, mut elsewhere) = (Vec::new(), Vec::new());
    if !query.is_blank() {
        // Enough to see beyond the matches on this drive.
        const WIDE: usize = 1_000;
        let wide = if drive.is_some() { WIDE } else { limit };
        let everywhere = || files(core, s, &query, typed, wide, Reach::Similar, cancel);
        let found = if here.is_empty() {
            everywhere()
        } else {
            std::thread::scope(|scope| {
                let (done, answer) = mpsc::sync_channel(1);
                scope.spawn(move || done.send(everywhere()));
                answer.recv_timeout(TOGETHER).or_else(|_| {
                    let soon = here.iter().take(r.rows).map(|h| row(h, "This folder"));
                    early(items.iter().cloned().chain(soon).collect());
                    answer.recv()
                })
            })
            .unwrap_or(Files {
                hits: Vec::new(),
                status: ScopeStatus::Incomplete,
                similar: false,
                has_hidden: false,
            })
        };
        special = found.section("");
        has_hidden |= found.has_hidden;
        let complete = found.hits.len() < wide;
        if folder.is_none() {
            status = found.status;
        }
        (same_drive, elsewhere) = found.hits.into_iter().partition(|h| drive.is_some_and(|d| is_on(h, d)));
        if let Some(letter) = drive.filter(|_| !complete && same_drive.len() < limit) {
            same_drive =
                files(core, s, &scoped(&format!("{letter}:")), typed, limit, Reach::Exact, cancel).hits;
        }
        for list in [&mut same_drive, &mut elsewhere] {
            list.retain(|h| !here.iter().any(|l| l.id == h.id));
        }
    }
    let found = [here.len(), same_drive.len(), elsewhere.len()];
    let sections = found.iter().filter(|n| **n > 0).count();
    let shares = if sections > 1 { share(r.rows, found) } else { [limit; 3] };
    if let Some(letter) = only_a_drive(&query) {
        items.extend(places::drive_row(core, letter));
    }
    for (i, hits) in [here, same_drive, elsewhere].into_iter().enumerate() {
        let title = match i {
            0 if !special.is_empty() => "This folder",
            _ if !special.is_empty() => special,
            _ if sections < 2 => "",
            0 => "This folder",
            1 => "This drive",
            _ if drive.is_some() => "Other drives",
            _ => "Everywhere",
        };
        items.extend(hits.iter().take(shares[i]).map(|h| row(h, title)));
    }
    let remark = match query.warnings.first() {
        Some(w) => Message { warning: true, ..message(sentence(w), "") },
        None if items.is_empty() && has_hidden && !s.search.show_hidden => {
            message("Only hidden items match", "")
        }
        None if items.is_empty() => nothing(core, &query, typed, status),
        None => match (status, drive) {
            (ScopeStatus::NotIndexed, Some(d)) => {
                message(format!("{d}: is not in the index"), "Turn it on in the settings, under Indexing.")
            }
            _ => Message::default(),
        },
    };
    (items, remark, has_hidden)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_share_the_rows() {
        assert_eq!(share(8, [20, 20, 20]), [4, 2, 2]);
        assert_eq!(share(8, [1, 20, 20]), [1, 5, 2]);
        assert_eq!(share(8, [0, 20, 20]), [0, 6, 2]);
        assert_eq!(share(8, [20, 1, 0]), [7, 1, 0]);
        assert_eq!(share(6, [9, 9, 9]), [2, 2, 2]);
        assert_eq!(share(8, [1, 1, 1]), [1, 1, 1]);
    }

    #[test]
    fn what_the_index_does_not_know_is_read_from_the_folder() {
        let dir = std::env::temp_dir().join(format!("fynder-disk-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Rust Projects")).unwrap();
        std::fs::write(dir.join("other.txt"), "").unwrap();
        let find = |text: &str| {
            let query = parse(text, &ParseContext::default()).unwrap();
            let hits = on_disk(dir.to_str().unwrap(), &query, false, &mut false);
            hits.iter().map(|h| (h.name().to_string(), h.is_dir())).collect::<Vec<_>>()
        };
        assert_eq!(find("rust projects"), [("Rust Projects".to_string(), true)]);
        assert_eq!(find("other"), [("other.txt".to_string(), false)]);
        assert!(find("nothing").is_empty() && find("").is_empty() && find("size:>1mb other").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_drive_alone() {
        let drive = |text: &str| only_a_drive(&parse(text, &ParseContext::default()).unwrap());
        assert_eq!((drive("e:"), drive(r"E:\\ ".trim())), (Some('E'), Some('E')));
        assert_eq!(
            (drive("E: x"), drive("E: video:"), drive(r"E:\\a\\"), drive("e")),
            (None, None, None, None)
        );
    }

    #[test]
    fn drives() {
        assert_eq!(drive_of(r"e:\Projects"), Some('E'));
        assert_eq!(drive_of("D:"), Some('D'));
        assert_eq!(drive_of(r"\\server\share"), None);
        assert_eq!(drive_of(""), None);
    }
}
