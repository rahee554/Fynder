//! What the launcher and the Explorer bar show for a text: files from the index, apps, commands, web
//! keywords and the calculator. Runs on one worker thread; a new request cancels the previous one.
use index_engine::{ScopeStatus, SearchOptions};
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
use search_core::{text, CancelToken, Hit, StableId};
use std::collections::HashSet;
use std::sync::Arc;
use windows_platform::events::{TypeHost, TypeTarget};
use windows_platform::explorer::dialogs;
use windows_platform::sys;

use crate::core::Core;
use crate::format;
use crate::item::{Item, Kind, APP_VOLUME};
use crate::places;

/// Rows handed to the launcher; the list scrolls.
const MAX_ITEMS: usize = 50;
const PER_SOURCE: usize = 8;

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
}

#[derive(Clone, Debug, Default)]
pub struct Message {
    pub title: String,
    pub detail: String,
    pub warning: bool,
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub surface: Surface,
    pub seq: u64,
    pub items: Vec<Item>,
    /// Why there is nothing, or a remark about the query.
    pub message: Message,
    pub folder: Option<String>,
}

#[derive(Default)]
struct Slot {
    next: Option<(Request, CancelToken)>,
    stop: bool,
}

pub struct Searcher {
    slot: Arc<(Mutex<Slot>, Condvar)>,
    source: CancelSource,
}

impl Searcher {
    pub fn new(core: Arc<Core>, deliver: impl Fn(Reply) + Send + 'static) -> std::io::Result<Searcher> {
        let slot = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let inbox = slot.clone();
        std::thread::Builder::new().name("queries".into()).spawn(move || loop {
            let (request, cancel) = {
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
            let reply = answer(&core, request, &cancel);
            if !cancel.is_cancelled() {
                deliver(reply);
            }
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

fn answer(core: &Core, mut request: Request, cancel: &CancelToken) -> Reply {
    if request.folder.is_none() {
        request.folder = request.host.and_then(|h| host_folder(core, h));
    }
    let settings = core.settings();
    let (mut items, message) = match request.surface {
        _ if request.places => places::list(core, &request),
        Surface::Launcher => launcher(core, &settings, &request, cancel),
        Surface::Bar => bar(core, &settings, &request, cancel),
    };
    let favorites: HashSet<StableId> =
        core.with_history(|h| h.usage.favorites().iter().map(|e| e.id).collect());
    for item in items.iter_mut().filter(|i| i.section != places::FAVORITES) {
        item.favorite = item.id().is_some_and(|id| favorites.contains(&id));
    }
    Reply { surface: request.surface, seq: request.seq, items, message, folder: request.folder }
}

fn host_folder(core: &Core, host: TypeTarget) -> Option<String> {
    match host.host {
        TypeHost::Explorer => core.explorer.active_folder(host.top).ok().flatten(),
        TypeHost::Desktop => sys::desktop_folder(),
        TypeHost::FileDialog => dialogs::current_folder(host.top),
    }
}

fn message(title: impl Into<String>, detail: impl Into<String>) -> Message {
    Message { title: title.into(), detail: detail.into(), warning: false }
}

/// The entries that `recent:` and `fav:` leave over. `None`: all.
fn only(core: &Core, query: &Query) -> Option<Vec<StableId>> {
    core.with_history(|h| {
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
    })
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
        include_hidden: settings.search.show_hidden,
        ..Default::default()
    }
}

struct Files {
    hits: Vec<Hit>,
    status: ScopeStatus,
}

fn files(
    core: &Core,
    settings: &Settings,
    query: &Query,
    typed: &str,
    limit: usize,
    fuzzy: bool,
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
            let known = !hits.is_empty() || core.engine.lookup(&folder).is_some();
            if !settings.search.show_hidden {
                hits.retain(|h| h.flags & search_core::flags::HIDDEN == 0);
            }
            let status = if known { ScopeStatus::Ok } else { ScopeStatus::NotIndexed };
            return Files { hits, status };
        }
    }
    let mut options = options(core, settings, query, typed, limit);
    options.fuzzy &= fuzzy;
    let found = core.engine.search(query, &options, cancel);
    let mut hits = core.engine.resolve_all(&found.hits);
    // What lies in a folder that is in use matters more than its namesakes elsewhere.
    let nearby = core.with_history(|h| h.usage.nearby(format::now()));
    if !nearby.is_empty() {
        for h in &mut hits {
            let parent = text::fold(h.parent().trim_end_matches('\\'));
            h.score += nearby.get(&parent).copied().unwrap_or(0);
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
    }
    Files { hits, status: found.scope }
}

pub(crate) fn nothing(query: &Query, status: ScopeStatus, scanning: bool) -> Message {
    let place = match &query.scope {
        Scope::Drive(letter) => format!("{letter}:"),
        Scope::Dir(dir) => dir.clone(),
        Scope::Global => "This place".into(),
    };
    match status {
        ScopeStatus::NotIndexed => message(
            format!("{place} is not in the index"),
            "Drives and folders are on the Indexing page of the settings.",
        ),
        _ if scanning || status == ScopeStatus::Incomplete => message(
            "Nothing yet",
            "The index is still being built. Results appear as soon as they are known.",
        ),
        _ => message("No matches", "Try fewer letters, or check the spelling."),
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

fn launcher(core: &Core, s: &Settings, r: &Request, cancel: &CancelToken) -> (Vec<Item>, Message) {
    let typed = r.text.trim();
    if typed.is_empty() && r.scope.is_none() {
        return suggestions(core, s);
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
            return (items, Message { warning: true, ..message(sentence(&e.0), "") });
        }
    };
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
    let marked = query.filters.recent || query.filters.favorite;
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
    if !query.filters.app && !query.is_blank() {
        let found = files(core, s, &query, typed, MAX_ITEMS, true, cancel);
        status = found.status;
        let offline = core.offline_slots();
        others.extend(
            found
                .hits
                .iter()
                .map(|h| source_item(Source::File, h.score, Item::found(h, &query.terms, &offline))),
        );
    }
    let limits = if plain {
        Limits { max_total: MAX_ITEMS, per_source: PER_SOURCE }
    } else {
        Limits { max_total: 200, per_source: 0 }
    };
    let mut items = payloads(compose(Candidates { calc, exact, others }, limits));
    if items.is_empty() {
        let scanning = core.summary().busy;
        let why = nothing(&query, status, scanning);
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
                items.push(Item::new(
                    Kind::Web { url: url.clone() },
                    name,
                    format!("No matches on this PC. Opens {} in your browser", web::host(&url)),
                ));
            }
        }
    }
    (items, remark)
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
    // Deleted and renamed files drop out as soon as the index knows.
    Some(Item::from_hit(&core.engine.lookup(&e.path)?, &[]))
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
fn bar(core: &Core, s: &Settings, r: &Request, cancel: &CancelToken) -> (Vec<Item>, Message) {
    let typed = r.text.trim();
    let place = r.scope.as_deref().or(r.folder.as_deref());
    let mut items = Vec::new();
    // Only commands that belong to a folder, so that a file called "lock" never locks the PC.
    if let Some(folder) = place {
        match commands::resolve_builtin(typed, true, &s.disabled_commands()) {
            Ok(Some(m)) if m.argument.is_some() || m.id == CommandId::ParentFolder => {
                items.push(builtin(m.id, m.argument, Some(folder)));
            }
            Err(CommandError::BadName(why)) => return (items, Message { warning: true, ..message(why, "") }),
            _ => {}
        }
    }
    let query = match parse(typed, &parse_context(s)) {
        Ok(q) => q,
        Err(e) => return (items, Message { warning: true, ..message(sentence(&e.0), "") }),
    };
    if query.is_blank() && r.scope.is_none() {
        return (items, Message::default());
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
    let mut here = Vec::new();
    if let Some(folder) = folder {
        // Loose matches are only worth the best places when there is nothing else.
        let found = files(core, s, &scoped(folder), typed, limit, false, cancel);
        (here, status) = (found.hits, found.status);
    }
    let (mut same_drive, mut elsewhere) = (Vec::new(), Vec::new());
    if !query.is_blank() {
        // Enough to see beyond the matches on this drive.
        const WIDE: usize = 1_000;
        let wide = if drive.is_some() { WIDE } else { limit };
        let found = files(core, s, &query, typed, wide, true, cancel);
        let complete = found.hits.len() < wide;
        if folder.is_none() {
            status = found.status;
        }
        (same_drive, elsewhere) = found.hits.into_iter().partition(|h| drive.is_some_and(|d| is_on(h, d)));
        if let Some(letter) = drive.filter(|_| !complete && same_drive.len() < limit) {
            same_drive = files(core, s, &scoped(&format!("{letter}:")), typed, limit, false, cancel).hits;
        }
        for list in [&mut same_drive, &mut elsewhere] {
            list.retain(|h| !here.iter().any(|l| l.id == h.id));
        }
    }
    let found = [here.len(), same_drive.len(), elsewhere.len()];
    let sections = found.iter().filter(|n| **n > 0).count();
    let shares = if sections > 1 { share(r.rows, found) } else { [limit; 3] };
    let offline = core.offline_slots();
    for (i, hits) in [here, same_drive, elsewhere].into_iter().enumerate() {
        let title = match i {
            _ if sections < 2 => "",
            0 => "This folder",
            1 => "This drive",
            _ if drive.is_some() => "Other drives",
            _ => "Everywhere",
        };
        let row = |h: &Hit| Item { section: title, ..Item::found(h, &query.terms, &offline) };
        items.extend(hits.iter().take(shares[i]).map(row));
    }
    let remark = match query.warnings.first() {
        Some(w) => Message { warning: true, ..message(sentence(w), "") },
        None if items.is_empty() => nothing(&query, status, core.summary().busy),
        None => match (status, drive) {
            (ScopeStatus::NotIndexed, Some(d)) => {
                message(format!("{d}: is not in the index"), "Turn it on in the settings, under Indexing.")
            }
            _ => Message::default(),
        },
    };
    (items, remark)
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
    fn drives() {
        assert_eq!(drive_of(r"e:\Projects"), Some('E'));
        assert_eq!(drive_of("D:"), Some('D'));
        assert_eq!(drive_of(r"\\server\share"), None);
        assert_eq!(drive_of(""), None);
    }
}
