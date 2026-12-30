//! The deep search query: filter chips, saved searches and the worker thread that runs the query.
//! The newest request wins and cancels the one before.
use index_engine::{Hidden, Ranked, SearchOptions, SortKey};
use launcher_core::settings::Settings;
use parking_lot::{Condvar, Mutex};
use search_core::cancel::CancelSource;
use search_core::parser::{parse, CustomFilter};
use search_core::query::{Query, Term};
use search_core::{flags, kinds, text, CancelToken, StableId};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::selection::{locate, Mark};
use super::tidy::{self, Found};
use crate::core::Core;
use crate::format;
use crate::search::{apply_scope, nothing, options, parse_context, sentence, with_hidden, Fix, Message};

/// Rows that are searched by id for a remembered row whose record changed.
const LOOK_DEEP: usize = 50_000;
const MAX_SAVED: usize = 50;
/// Files that are offered for a folder at once; each is looked up.
const GATHER_MAX: usize = 20_000;
/// How far back the choices of "Modified" reach, in the order of `deep-search.slint`; the first one is
/// "Any time".
const AGES: [Option<i64>; 5] = [None, Some(DAY), Some(7 * DAY), Some(30 * DAY), Some(365 * DAY)];
const DAY: i64 = 86_400;
/// Results that a search for a number keeps. The number itself is not limited by it.
const COUNT_KEEP: usize = 1_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Chip {
    All,
    /// A filter keyword with its colon.
    Token(String),
    Saved(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub name: String,
    /// Empty: everywhere.
    pub scope: String,
    pub query: String,
}

/// The chips with their labels; `custom` marks the ones the user made.
pub fn chips(filters: &[CustomFilter], saved: &[Saved]) -> Vec<(String, Chip, bool)> {
    let token = |label: &str, t: &str| (label.to_string(), Chip::Token(t.to_string()), false);
    let mut out = vec![
        ("All".to_string(), Chip::All, false),
        token("Folders", "folder:"),
        token("Files", "file:"),
        token("Documents", "doc:"),
        token("Pictures", "pic:"),
        token("Video", "video:"),
        token("Audio", "audio:"),
        token("Apps", "app:"),
    ];
    out.extend(filters.iter().map(|f| (f.keyword.clone(), Chip::Token(format!("{}:", f.keyword)), true)));
    out.extend(saved.iter().enumerate().map(|(i, s)| (s.name.clone(), Chip::Saved(i), true)));
    out
}

/// A chip as a query of its own. Not as the first word, where a filter `c:` would be drive C.
fn chip_text(chip: &str) -> String {
    format!("\"\" {chip}")
}

/// Narrows the typed query by the chip: both have to hold. False: nothing can match both.
pub fn combine(query: &mut Query, chip: Query) -> bool {
    // `inside` stays as typed: a chip narrows the list and must not bring more into it.
    let (q, c) = (&mut query.filters, chip.filters);
    if q.dirs.is_some() && c.dirs.is_some() && q.dirs != c.dirs {
        return false;
    }
    q.dirs = q.dirs.or(c.dirs);
    if q.exts.is_empty() {
        q.exts = c.exts;
    } else if !c.exts.is_empty() {
        q.exts.retain(|e| c.exts.contains(e));
        if q.exts.is_empty() {
            return false;
        }
    }
    if let Some(tags) = c.tags {
        q.tags.get_or_insert_default().extend(tags);
    }
    q.app |= c.app;
    // The engine adds the program extensions to the others, which would widen instead of narrow.
    if q.app && !q.exts.is_empty() {
        q.exts.retain(|e| kinds::APP.contains(&e.as_str()));
        q.app = false;
        if q.exts.is_empty() {
            return false;
        }
    }
    query.within.extend(chip.within);
    true
}

/// Narrows by the choice of "Modified". A date the user typed wins. False: no date was chosen.
pub fn limit_age(query: &mut Query, choice: usize, now: i64) -> bool {
    let Some(age) = AGES.get(choice).copied().flatten() else { return false };
    query.filters.modified.get_or_insert((now - age, i64::MAX));
    true
}

/// The order of the list: with a chosen date and no text there is no best match, so the newest come
/// first until a column is picked.
pub fn order(sort: SortKey, descending: bool, query: &Query, dated: bool) -> (SortKey, bool) {
    if dated && sort == SortKey::Relevance && query.terms.is_empty() {
        (SortKey::Modified, true)
    } else {
        (sort, descending)
    }
}

fn one_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

/// The saved search that asks exactly this.
pub fn find<'a>(list: &'a [Saved], scope: &str, query: &str) -> Option<&'a Saved> {
    list.iter().find(|s| s.scope == one_line(scope) && s.query == one_line(query))
}

/// Adds a search, replacing one of the same name.
pub fn remember(list: &mut Vec<Saved>, name: &str, scope: &str, query: &str) {
    let new = Saved { name: one_line(name), scope: one_line(scope), query: one_line(query) };
    list.retain(|s| !s.name.eq_ignore_ascii_case(&new.name));
    list.push(new);
    let extra = list.len().saturating_sub(MAX_SAVED);
    list.drain(..extra);
}

pub fn parse_saved(text: &str) -> Vec<Saved> {
    let line = |l: &str| {
        let mut parts = l.splitn(3, '\t');
        let (name, scope, query) = (parts.next()?, parts.next()?, parts.next()?);
        (!name.is_empty()).then(|| Saved { name: name.into(), scope: scope.into(), query: query.into() })
    };
    text.lines().filter_map(line).take(MAX_SAVED).collect()
}

/// Only a file that is not there means that there are none: one that can not be read must not be
/// replaced.
pub fn read_saved(path: &Path) -> std::io::Result<Vec<Saved>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(parse_saved(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

pub fn write_saved(path: &Path, list: &[Saved]) -> std::io::Result<()> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _writing = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let text: String = list.iter().map(|s| format!("{}\t{}\t{}\n", s.name, s.scope, s.query)).collect();
    launcher_core::write_atomic(path, text.as_bytes())
}

/// What to keep when the list is made again for the same question.
#[derive(Default)]
pub struct Keep {
    pub all: bool,
    /// The selection, then the anchor and the current row if they are there.
    pub marks: Vec<Mark>,
    pub selected: usize,
    pub anchor: Option<usize>,
    pub current: Option<usize>,
}

pub struct Kept {
    pub all: bool,
    pub selected: Vec<usize>,
    pub anchor: Option<usize>,
    pub current: Option<usize>,
}

pub struct Request {
    pub seq: u64,
    pub text: String,
    pub scope: Option<String>,
    /// Filter keyword of the active chip.
    pub chip: Option<String>,
    /// The filter keywords of all chips, for the numbers on them; `None` where there is no number.
    pub chips: Vec<Option<String>>,
    /// The tag chosen under "Tags".
    pub tag: Option<String>,
    /// Only what is in the basket.
    pub basket: bool,
    /// Hidden items as well: Ctrl+H.
    pub hidden: bool,
    /// Files are brought to this folder: what is in it already is left out.
    pub gather: Option<String>,
    /// Only these: duplicates or empty folders that were found.
    pub found: Option<Arc<Found>>,
    /// The choice of "Modified", 0 for any time.
    pub age: usize,
    pub sort: SortKey,
    pub descending: bool,
    pub keep: Option<Keep>,
}

pub struct Answer {
    pub seq: u64,
    pub hits: Arc<Vec<Ranked>>,
    pub terms: Vec<Term>,
    pub message: Message,
    /// The order the hits are in.
    pub order: (SortKey, bool),
    /// False: there was nothing to search for.
    pub asked: bool,
    pub elapsed: Duration,
    /// Hidden items match as well and are not in the list.
    pub has_hidden: bool,
    pub kept: Option<Kept>,
    /// See `tidy::Shown`.
    pub firsts: HashMap<usize, (usize, usize)>,
    /// What the hits are taken from, if they are duplicates or empty folders.
    pub found: Option<Arc<Found>>,
}

/// How many results each chip has.
pub struct Counts {
    pub seq: u64,
    pub counts: Vec<Option<usize>>,
    pub elapsed: Duration,
}

pub enum Reply {
    Answer(Box<Answer>),
    Counts(Counts),
}

#[derive(Default)]
struct Slot {
    next: Option<(Request, CancelToken)>,
    stop: bool,
}

pub struct Worker {
    slot: Arc<(Mutex<Slot>, Condvar)>,
    source: CancelSource,
}

impl Worker {
    pub fn new(core: Arc<Core>, deliver: impl Fn(Reply) + Send + 'static) -> std::io::Result<Worker> {
        let slot = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let inbox = slot.clone();
        std::thread::Builder::new().name("deep queries".into()).spawn(move || loop {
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
            let answer = run(&core, &request, &cancel);
            if cancel.is_cancelled() {
                continue;
            }
            let shown = answer.asked.then_some(answer.hits.len());
            deliver(Reply::Answer(Box::new(answer)));
            // After the list, so that it does not wait for them.
            let counts = count(&core, &request, shown, &cancel);
            if !cancel.is_cancelled() {
                deliver(Reply::Counts(counts));
            }
        })?;
        Ok(Worker { slot, source: CancelSource::default() })
    }

    pub fn submit(&self, request: Request) {
        let mut slot = self.slot.0.lock();
        slot.next = Some((request, self.source.next()));
        self.slot.1.notify_one();
    }

    pub fn cancel(&self) {
        self.source.next();
        self.slot.0.lock().next = None;
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
        self.slot.0.lock().stop = true;
        self.slot.1.notify_one();
    }
}

/// Not what lies in the folder already, not the folder itself, and none that it is in.
fn can_be_brought(path: &str, dir: &str) -> bool {
    let (path, dir) = (text::fold(path), text::fold(dir));
    let (path, dir) = (path.trim_end_matches('\\'), dir.trim_end_matches('\\'));
    let within = |a: &str, b: &str| a == b || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('\\'));
    !within(path, dir) && !within(dir, path)
}

fn warning(title: String) -> Message {
    Message { title, warning: true, ..Default::default() }
}

/// What the request asks for with the filter `chip`.
pub struct Question {
    pub query: Query,
    /// The chip and the text can both hold.
    pub possible: bool,
    /// A time was chosen under "Modified".
    dated: bool,
}

pub fn question(request: &Request, chip: Option<&str>, settings: &Settings) -> Result<Question, Message> {
    let context = parse_context(settings);
    let read = |text: &str| parse(text, &context).map_err(|e| warning(sentence(&e.0)));
    let mut query = read(request.text.trim())?;
    if let Some(scope) = &request.scope {
        apply_scope(&mut query, scope);
    }
    let mut possible = true;
    if let Some(chip) = chip {
        possible = combine(&mut query, read(&chip_text(chip))?);
    }
    if let Some(tag) = &request.tag {
        query.filters.tags.get_or_insert_default().push(text::fold(tag));
    }
    let dated = limit_age(&mut query, request.age, format::now());
    Ok(Question { query, possible, dated })
}

pub fn choices(
    core: &Core,
    request: &Request,
    settings: &Settings,
    query: &Query,
    limit: usize,
) -> SearchOptions {
    let mut opts = options(core, settings, query, request.text.trim(), limit);
    if request.basket {
        let basket = core.basket_ids();
        opts.only = Some(match opts.only.take() {
            Some(ids) => {
                let inside: HashSet<StableId> = basket.into_iter().collect();
                ids.into_iter().filter(|id| inside.contains(id)).collect()
            }
            None => basket,
        });
        // Put in on purpose.
        opts.hidden = Hidden::All;
    }
    opts
}

/// `shown`: the length of the list on screen, which is the number of its own chip.
fn count(core: &Core, request: &Request, shown: Option<usize>, cancel: &CancelToken) -> Counts {
    let started = Instant::now();
    let settings = with_hidden(core.settings(), request.hidden);
    let mut counts = vec![None; request.chips.len()];
    let base = question(request, None, &settings).ok().filter(|q| request.basket || !q.query.is_blank());
    // Not while files are brought to a folder: what is there already would be counted as well.
    if let Some(shown) =
        shown.filter(|_| base.is_some() && request.gather.is_none() && request.found.is_none())
    {
        for (chip, count) in request.chips.iter().zip(&mut counts) {
            // The first one is "All", the others without a keyword are saved searches.
            *count = match chip.as_deref() {
                chip if chip == request.chip.as_deref() => Some(shown),
                Some("") => count_of(core, request, None, &settings, cancel),
                Some(chip) => count_of(core, request, Some(chip), &settings, cancel),
                None => None,
            };
            if cancel.is_cancelled() {
                break;
            }
        }
    }
    Counts { seq: request.seq, counts, elapsed: started.elapsed() }
}

fn count_of(
    core: &Core,
    request: &Request,
    chip: Option<&str>,
    settings: &Settings,
    cancel: &CancelToken,
) -> Option<usize> {
    let q = question(request, chip, settings).ok()?;
    if !q.possible {
        return Some(0);
    }
    let opts = choices(core, request, settings, &q.query, COUNT_KEEP);
    Some(core.engine.search(&q.query, &opts, cancel).total)
}

fn run(core: &Core, request: &Request, cancel: &CancelToken) -> Answer {
    let started = Instant::now();
    let mut answer = Answer {
        seq: request.seq,
        hits: Arc::default(),
        terms: Vec::new(),
        message: Message::default(),
        order: (request.sort, request.descending),
        asked: false,
        elapsed: Duration::ZERO,
        has_hidden: false,
        kept: None,
        firsts: HashMap::new(),
        found: request.found.clone(),
    };
    let settings = with_hidden(core.settings(), request.hidden);
    let typed = request.text.trim();
    let Question { query, possible, dated } = match question(request, request.chip.as_deref(), &settings) {
        Ok(q) => q,
        Err(why) => {
            answer.message = why;
            return answer;
        }
    };
    answer.order = order(request.sort, request.descending, &query, dated);
    if query.is_blank() && !request.basket && request.found.is_none() {
        answer.message = Message {
            title: "Search files and folders".into(),
            detail: "Type part of a name, or choose a filter above.".into(),
            fix: Fix::Start,
            ..Default::default()
        };
        return answer;
    }
    answer.asked = true;
    let mut hits = Vec::new();
    let mut status = Default::default();
    if let Some(found) = &request.found {
        // The groups stay together, whatever the order of the columns.
        answer.order = (SortKey::Relevance, false);
        let matching = (!query.is_blank() || request.basket).then(|| {
            let opts = choices(core, request, &settings, &query, usize::MAX);
            let hits = if possible { core.engine.search(&query, &opts, cancel).hits } else { Vec::new() };
            hits.iter().filter_map(|h| core.engine.resolve(h.record)).map(|h| h.id).collect::<HashSet<_>>()
        });
        let shown = tidy::rows(core, found, matching.as_ref());
        (hits, answer.firsts) = (shown.hits, shown.firsts);
    } else if possible {
        let mut opts = choices(core, request, &settings, &query, usize::MAX);
        (opts.sort, opts.descending) = answer.order;
        if request.gather.is_some() && !request.basket {
            // Nothing is moved that the user does not see otherwise.
            opts.hidden = Hidden::None;
        }
        let found = core.engine.search(&query, &opts, cancel);
        (hits, status, answer.has_hidden) = (found.hits, found.scope, found.has_hidden);
    }
    if let Some(dir) = request.gather.as_ref().filter(|_| request.found.is_none()) {
        let own = flags::HIDDEN | flags::SYSTEM;
        hits.retain({
            let mut room = GATHER_MAX;
            move |h| {
                let fits = room > 0
                    && !cancel.is_cancelled()
                    && core
                        .engine
                        .resolve(h.record)
                        .is_some_and(|h| h.flags & own == 0 && can_be_brought(&h.path, dir));
                room -= usize::from(fits);
                fits
            }
        });
        answer.has_hidden = false;
    }
    if let Some(w) = query.warnings.first() {
        answer.message = warning(sentence(w));
    } else if hits.is_empty() {
        answer.message = nothing(core, &query, typed, status);
        if answer.has_hidden && !settings.search.show_hidden {
            answer.message.fix = Fix::None;
            answer.message.title = "Only hidden items match".into();
            answer.message.detail = "Press Ctrl+H, or click the eye above.".into();
        } else if request.gather.is_some() {
            answer.message = Message {
                title: "Nothing to bring here".into(),
                detail: "Everything with these words is in the folder already.".into(),
                ..Default::default()
            };
        }
        if let Some(found) = &request.found {
            let what = match (found.large_only, found.one_folder) {
                (true, _) => "Files of 1 MB and more were compared. ",
                (_, true) => "No file in this folder has a copy, neither here nor anywhere else. ",
                _ => "",
            };
            answer.message = Message {
                title: "Nothing to tidy up here".into(),
                detail: format!("{what}Esc goes back to the search."),
                ..Default::default()
            };
        } else if request.basket {
            answer.message = Message { title: "Nothing in the basket matches".into(), ..Default::default() };
            let all = question(request, None, &settings).is_ok_and(|q| q.query.is_blank());
            if all && request.chip.is_none() {
                answer.message = Message {
                    title: "What was in the basket is gone".into(),
                    detail: "It was deleted, or moved to a place that Fynder does not know.".into(),
                    fix: Fix::Empty,
                    ..Default::default()
                };
                return answer;
            }
            answer.message.detail = "Ctrl+B shows everything again.".into();
        }
        if dated && answer.message.title == "No matches" {
            answer.message.detail = "Try another time under Modified, or fewer letters.".into();
        }
    }
    answer.kept = request.keep.as_ref().map(|keep| {
        let id_of = |r| core.engine.resolve(r).map(|h| h.id);
        let found = locate(hits.iter().map(|h| h.record), &keep.marks, id_of, LOOK_DEEP);
        let at = |i: Option<usize>| i.and_then(|i| found.get(i).copied().flatten());
        Kept {
            all: keep.all,
            selected: found.iter().take(keep.selected).copied().flatten().collect(),
            anchor: at(keep.anchor),
            current: at(keep.current),
        }
    });
    answer.hits = Arc::new(hits);
    answer.terms = query.terms;
    answer.elapsed = started.elapsed();
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use search_core::parser::ParseContext;

    fn q(text: &str) -> Query {
        let context = ParseContext { custom_filters: Vec::new(), now: 1_800_000_000, utc_offset: 0 };
        parse(text, &context).expect("query")
    }

    fn joined(typed: &str, chip: &str) -> Option<Query> {
        let mut query = q(typed);
        combine(&mut query, q(&chip_text(chip))).then_some(query)
    }

    #[test]
    fn only_what_is_elsewhere_can_be_brought() {
        let dir = r"G:\Clients\ACME\";
        for elsewhere in [r"D:\ACME notes.txt", r"G:\Clients\ACME old", r"C:\Users\me\Downloads\acme"] {
            assert!(can_be_brought(elsewhere, dir), "{elsewhere}");
        }
        for not in [r"g:\clients\acme", r"G:\Clients\ACME\a\acme.pdf", r"G:\Clients", "G:"] {
            assert!(!can_be_brought(not, dir), "{not}");
        }
    }

    #[test]
    fn every_built_in_chip_filters() {
        for (label, chip, custom) in chips(&[], &[]) {
            assert!(!custom);
            match chip {
                Chip::Token(t) => {
                    assert_eq!(q(&chip_text(&t)), q(&t), "{label}");
                    assert!(!q(&t).filters.is_empty(), "{label}");
                }
                _ => assert_eq!(chip, Chip::All),
            }
        }
    }

    #[test]
    fn the_chip_of_a_one_letter_filter_is_not_a_drive() {
        let c = CustomFilter { keyword: "c".into(), exts: vec!["h".into()], dirs: None, folders: Vec::new() };
        let context = ParseContext { custom_filters: vec![c], now: 1_800_000_000, utc_offset: 0 };
        let chip = parse(&chip_text("c:"), &context).expect("query");
        assert_eq!((chip.filters.exts, chip.scope), (vec!["h".to_string()], q("").scope));
    }

    #[test]
    fn chip_and_typed_text_both_hold() {
        let both = joined("E: report", "doc:").expect("possible");
        assert_eq!(both.scope, q("E: report").scope);
        assert_eq!(both.terms, q("report").terms);
        assert_eq!(both.filters.exts, q("doc:").filters.exts);
        assert_eq!(joined("*.pdf", "doc:").expect("pdf is a document").filters.exts, ["pdf"]);
        assert!(!joined("report", "doc:").expect("possible").filters.inside, "a chip only narrows");
        assert!(joined("report *.pdf", "doc:").expect("possible").filters.inside);
        assert_eq!(joined("*.pdf", "pic:"), None);
        assert_eq!(joined("folder:", "file:"), None);
        assert_eq!(joined("*.txt", "app:"), None);
        let programs = joined("*.exe", "app:").expect("possible");
        assert_eq!((programs.filters.exts, programs.filters.app), (vec!["exe".to_string()], false));
        assert!(joined("setup", "app:").expect("possible").filters.app);
    }

    #[test]
    fn a_chosen_date_narrows_unless_one_is_typed() {
        let now = 1_800_000_000;
        let mut query = q("report");
        assert!(!limit_age(&mut query, 0, now) && !limit_age(&mut query, AGES.len(), now));
        assert_eq!(query, q("report"));
        for (choice, days) in [(1, 1), (2, 7), (3, 30), (4, 365)] {
            let mut query = joined("report", "doc:").expect("possible");
            assert!(limit_age(&mut query, choice, now));
            assert_eq!(query.filters.modified, Some((now - days * DAY, i64::MAX)));
            assert_eq!(query.filters.exts, q("doc:").filters.exts);
        }
        let mut typed = q("report modified:2020");
        assert!(limit_age(&mut typed, 1, now));
        assert_eq!(typed.filters.modified, q("modified:2020").filters.modified);
        let mut alone = q("");
        assert!(limit_age(&mut alone, 2, now) && !alone.is_blank());
    }

    #[test]
    fn a_date_without_text_lists_the_newest_first() {
        let newest = (SortKey::Modified, true);
        assert_eq!(order(SortKey::Relevance, false, &q(""), true), newest);
        assert_eq!(order(SortKey::Relevance, false, &q("folder:"), true), newest);
        for (query, dated) in [("report", true), ("", false)] {
            assert_eq!(order(SortKey::Relevance, false, &q(query), dated), (SortKey::Relevance, false));
        }
        assert_eq!(order(SortKey::Name, false, &q(""), true), (SortKey::Name, false));
    }

    #[test]
    fn saved_searches_survive_the_file() {
        let mut list = Vec::new();
        remember(&mut list, "Invoices", r"D:\Work", "invoice *.pdf");
        remember(&mut list, "a\tb\nc", "", "size:>10mb");
        assert_eq!(find(&list, r"D:\Work", " invoice *.pdf ").map(|s| s.name.as_str()), Some("Invoices"));
        assert!(find(&list, "", "invoice *.pdf").is_none());
        remember(&mut list, "invoices", "", "invoice");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "a b c");
        let dir = std::env::temp_dir().join(format!("fynder-saved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let file = dir.join("saved.txt");
        write_saved(&file, &list).expect("written");
        assert_eq!(parse_saved(&std::fs::read_to_string(&file).expect("read")), list);
        std::fs::remove_dir_all(dir).expect("removed");
        assert!(parse_saved("broken\n\t\t\nx\ty").is_empty());
    }

    #[test]
    fn a_locked_file_of_saved_searches_is_not_taken_for_empty() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("fynder-saved-locked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let file = dir.join("saved-searches.txt");
        assert!(read_saved(&file).expect("not there yet").is_empty());
        let mut list = Vec::new();
        remember(&mut list, "Invoices", "", "invoice");
        write_saved(&file, &list).expect("written");
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).expect("locked");
        assert!(read_saved(&file).is_err());
        drop(held);
        assert_eq!(read_saved(&file).expect("read"), list);
        std::fs::remove_dir_all(dir).expect("removed");
    }
}
