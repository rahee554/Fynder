//! Finds files with the same content, empty files and empty folders. Reads only; what goes is
//! decided by the user afterwards. Everything here runs on worker threads.
use index_engine::{Ranked, SearchOptions};
use search_core::{flags, text, CancelToken, Query, RecordRef, Scope, StableId};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use windows_platform::shell::content::{self, Content, Stamp};

use crate::core::Core;
use crate::item::Item;

/// Rows at most; the largest groups go first.
pub const MAX_ROWS: usize = 50_000;
/// Without words and folder: only files from this size on. Smaller ones free nothing worth the reading.
const LARGE: u64 = 1 << 20;
/// A download has an empty file with its name while it runs, and programs fill a new file a little later.
const SETTLED: i64 = 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Duplicates,
    EmptyFiles,
    EmptyFolders,
    /// Both of them in one list.
    Empty,
}

struct Candidate {
    id: StableId,
    path: String,
    size: u64,
    modified: i64,
    /// Not in the folder that is tidied up: only shown, because its copies are in there.
    outside: bool,
}

#[derive(Clone, Debug)]
pub struct Copy {
    pub id: StableId,
    path: PathBuf,
    stamp: Stamp,
    outside: bool,
}

/// Files with the same content: the first ones are those to keep.
#[derive(Clone, Debug)]
pub struct Group {
    pub size: u64,
    pub copies: Vec<Copy>,
}

/// How many of these stay: all that are outside of the folder, but at least one.
fn stay<'a>(copies: impl Iterator<Item = &'a Copy>) -> usize {
    copies.filter(|c| c.outside).count().max(1)
}

impl Group {
    fn freed(&self) -> u64 {
        self.size * (self.copies.len() - stay(self.copies.iter())) as u64
    }
}

#[derive(Debug, Default)]
pub struct Found {
    pub groups: Vec<Group>,
    /// Files or folders with nothing in them.
    pub empty: Vec<StableId>,
    /// Not all of it: there were more than fit.
    pub cut: bool,
    /// Only files from [`LARGE`] on were compared.
    pub large_only: bool,
    /// The files of one folder were compared with those everywhere.
    pub one_folder: bool,
}

impl Found {
    /// What goes away when only the first ones of each group stay.
    pub fn freed(&self) -> u64 {
        self.groups.iter().map(Group::freed).sum()
    }

    /// After these were removed.
    pub fn without(&self, gone: &HashSet<StableId>) -> Found {
        let mut groups = self.groups.clone();
        groups.iter_mut().for_each(|g| g.copies.retain(|c| !gone.contains(&c.id)));
        groups.retain(|g| g.copies.len() > 1 && g.copies.iter().any(|c| !c.outside));
        let empty = self.empty.iter().filter(|id| !gone.contains(id)).copied().collect();
        Found { groups, empty, ..*self }
    }

    /// Whether this is a list of things with nothing in them.
    pub fn is_empties(&self) -> bool {
        self.groups.is_empty() && !self.empty.is_empty()
    }
}

/// Files that do their work by being there, such as the one that makes a folder a Python package. They are
/// empty on purpose.
fn is_a_sign(folded: &str) -> bool {
    let ends = [".lock", ".lck", ".pid", ".stamp", ".timestamp", ".flag", ".marker", ".tag", ".keep"];
    folded.starts_with('.')
        || matches!(folded, "__init__.py" | "__init__.pyi" | "py.typed")
        || ends.iter().any(|e| folded.ends_with(e))
}

/// How far the search is, in bytes that are read or in items that are looked at.
#[derive(Clone, Copy, Debug, Default)]
pub struct Progress {
    pub read: u64,
    pub total: u64,
}

/// Folders of Windows and of programs: copies there are on purpose.
fn is_theirs(folded: &str, theirs: &[String]) -> bool {
    theirs.iter().any(|t| folded.strip_prefix(t.as_str()).is_some_and(|rest| rest.starts_with('\\')))
}

fn theirs() -> Vec<String> {
    let vars = ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData", "APPDATA", "LOCALAPPDATA"];
    let fold = |v: String| text::fold(v.trim_end_matches('\\'));
    vars.iter().filter_map(|v| std::env::var(v).ok()).map(fold).filter(|v| !v.is_empty()).collect()
}

/// Whoever searches inside one of `theirs` means the files there.
fn unless_chosen(theirs: Vec<String>, scope: &Scope) -> Vec<String> {
    let Scope::Dir(chosen) = scope else { return theirs };
    let chosen = text::fold(chosen);
    let is_in = |t: &String| chosen == *t || is_theirs(&chosen, std::slice::from_ref(t));
    theirs.into_iter().filter(|t| !is_in(t)).collect()
}

/// `query`: what the list on screen asks for. Hidden items are never among the results.
pub fn find(
    core: &Core,
    job: Job,
    query: Query,
    opts: SearchOptions,
    cancel: &CancelToken,
    mut step: impl FnMut(Progress),
) -> Found {
    if job == Job::Empty {
        let mut half = |job, second: bool| {
            let step = |p: Progress| {
                let done = if second { p.total } else { 0 };
                step(Progress { read: done + p.read, total: 2 * p.total });
            };
            find_one(core, job, query.clone(), opts.clone(), cancel, step)
        };
        let (mut found, folders) = (half(Job::EmptyFiles, false), half(Job::EmptyFolders, true));
        found.empty.extend(folders.empty);
        found.cut |= folders.cut;
        return if cancel.is_cancelled() { Found::default() } else { found };
    }
    find_one(core, job, query, opts, cancel, step)
}

fn find_one(
    core: &Core,
    job: Job,
    mut query: Query,
    mut opts: SearchOptions,
    cancel: &CancelToken,
    step: impl FnMut(Progress),
) -> Found {
    let folders = job == Job::EmptyFolders;
    if query.filters.dirs.is_some_and(|dirs| dirs != folders) {
        return Found::default();
    }
    let everywhere = query.is_blank() && opts.only.is_none();
    query.filters.dirs = Some(folders);
    let (from, to) = query.filters.size.unwrap_or((0, u64::MAX));
    match job {
        Job::Duplicates => query.filters.size = Some((from.max(if everywhere { LARGE } else { 1 }), to)),
        Job::EmptyFiles if from > 0 => return Found::default(),
        Job::EmptyFiles => query.filters.size = Some((0, 0)),
        Job::EmptyFolders | Job::Empty => {}
    }
    opts.limit = usize::MAX;
    opts.hidden = index_engine::Hidden::None;
    let hits = core.engine.search(&query, &opts, cancel).hits;
    let theirs = unless_chosen(theirs(), &query.scope);
    let own = flags::HIDDEN | flags::SYSTEM;
    let mut list = Vec::new();
    for r in hits {
        if cancel.is_cancelled() {
            return Found::default();
        }
        let Some(hit) = core.engine.resolve(r.record) else { continue };
        if hit.flags & own != 0 || is_theirs(&text::fold(&hit.path), &theirs) {
            continue;
        }
        list.push(Candidate {
            id: hit.id,
            size: hit.size.unwrap_or(0),
            modified: hit.modified.unwrap_or(i64::MAX),
            path: hit.path,
            outside: false,
        });
    }
    match job {
        Job::Duplicates => {
            let one_folder = matches!(query.scope, Scope::Dir(_));
            if let Scope::Dir(folder) = &query.scope {
                list.extend(elsewhere(core, folder, &list, &theirs, cancel));
            }
            Found { large_only: everywhere, one_folder, ..duplicates(list, cancel, step) }
        }
        Job::EmptyFiles => {
            let settled = crate::format::now() - SETTLED;
            list.retain(|c| c.modified < settled && !is_a_sign(&file_name(&c.path)));
            empty(list, cancel, step, content::is_empty_file)
        }
        Job::EmptyFolders | Job::Empty => {
            list.retain(|c| cancel.is_cancelled() || core.engine.list_folder(&c.path, 1).is_empty());
            empty(list, cancel, step, content::is_empty_folder)
        }
    }
}

/// Files outside of `folder` that have the size of one of `list`, so that they can be the same.
fn elsewhere(
    core: &Core,
    folder: &str,
    list: &[Candidate],
    theirs: &[String],
    cancel: &CancelToken,
) -> Vec<Candidate> {
    let sizes: HashSet<u64> = list.iter().map(|c| c.size).filter(|&s| s > 0).collect();
    if sizes.is_empty() {
        return Vec::new();
    }
    let folder = [text::fold(folder)];
    let mut out = Vec::new();
    for hit in core.engine.files_of_size(&sizes, cancel) {
        let path = text::fold(&hit.path);
        if !hit.hidden && !is_theirs(&path, &folder) && !is_theirs(&path, theirs) {
            out.push(Candidate {
                id: hit.id,
                size: hit.size.unwrap_or(0),
                modified: hit.modified.unwrap_or(i64::MAX),
                path: hit.path,
                outside: true,
            });
        }
    }
    out
}

fn file_name(path: &str) -> String {
    text::fold(path.rsplit('\\').next().unwrap_or(path))
}

/// Those of `list` that have nothing in them on the disk either.
fn empty(
    list: Vec<Candidate>,
    cancel: &CancelToken,
    mut step: impl FnMut(Progress),
    is_empty: fn(&Path) -> bool,
) -> Found {
    let total = list.len() as u64;
    let mut found = Found::default();
    for (i, c) in list.into_iter().enumerate() {
        if cancel.is_cancelled() {
            return Found::default();
        }
        if found.empty.len() >= MAX_ROWS {
            found.cut = true;
            break;
        }
        if is_empty(Path::new(&c.path)) {
            found.empty.push(c.id);
        }
        step(Progress { read: i as u64 + 1, total });
    }
    found
}

/// More than one, and one of them in the folder.
fn can_be_copies<'a>(mut list: impl ExactSizeIterator<Item = &'a Candidate>) -> bool {
    list.len() > 1 && list.any(|c| !c.outside)
}

/// First by size, then by both ends, then by all of the content.
fn duplicates(list: Vec<Candidate>, cancel: &CancelToken, mut step: impl FnMut(Progress)) -> Found {
    let mut sizes: HashMap<u64, Vec<Candidate>> = HashMap::new();
    for c in list.into_iter().filter(|c| c.size > 0) {
        sizes.entry(c.size).or_default().push(c);
    }
    let mut sizes: Vec<(u64, Vec<Candidate>)> =
        sizes.into_iter().filter(|(_, l)| can_be_copies(l.iter())).collect();
    sizes.sort_by_key(|(size, l)| Reverse((size * (l.len() as u64 - 1), *size)));
    let mut progress = Progress { read: 0, total: sizes.iter().map(|(size, l)| size * l.len() as u64).sum() };
    let mut found = Found::default();
    let mut rows = 0;
    for (size, list) in sizes {
        if cancel.is_cancelled() {
            break;
        }
        if rows >= MAX_ROWS {
            found.cut = true;
            break;
        }
        let done = progress.read + size * list.len() as u64;
        for group in same_content(list, cancel, &mut |read| {
            progress.read = (progress.read + read).min(done);
            step(progress);
        }) {
            rows += group.copies.len();
            found.groups.push(group);
        }
        progress.read = done;
        step(progress);
    }
    found.groups.sort_by_key(|g| Reverse(g.freed()));
    found
}

/// Splits files of one size into groups with the same content.
fn same_content(list: Vec<Candidate>, cancel: &CancelToken, step: &mut dyn FnMut(u64)) -> Vec<Group> {
    // One file can be reached by several paths: that is no copy.
    let mut known = HashSet::new();
    let mut ends: HashMap<(u64, String), Vec<(Candidate, Stamp)>> = HashMap::new();
    for c in list {
        if cancel.is_cancelled() {
            return Vec::new();
        }
        let Ok(mut file) = Content::open(Path::new(&c.path)) else { continue };
        if file.stamp.size == 0 || !known.insert(file.stamp.file) {
            continue;
        }
        if let Ok(hash) = file.ends() {
            ends.entry((file.stamp.size, hash)).or_default().push((c, file.stamp));
        }
    }
    let mut out = Vec::new();
    for ((size, _), same) in ends.into_iter().filter(|(_, l)| can_be_copies(l.iter().map(|(c, _)| c))) {
        let mut whole: HashMap<String, Vec<(Candidate, Stamp)>> = HashMap::new();
        for (c, stamp) in same {
            let hash = Content::open(Path::new(&c.path)).and_then(|mut file| {
                if file.stamp != stamp {
                    return Err(std::io::Error::other("changed meanwhile"));
                }
                if file.is_short() {
                    return Ok(String::new());
                }
                file.whole(|read| {
                    step(read);
                    !cancel.is_cancelled()
                })
            });
            if cancel.is_cancelled() {
                return out;
            }
            if let Ok(hash) = hash {
                whole.entry(hash).or_default().push((c, stamp));
            }
        }
        for (_, mut same) in whole.into_iter().filter(|(_, l)| can_be_copies(l.iter().map(|(c, _)| c))) {
            same.sort_by_cached_key(|(c, _)| (!c.outside, keep_order(&c.path, c.modified)));
            let copies = same.into_iter().map(|(c, stamp)| Copy {
                id: c.id,
                path: c.path.into(),
                stamp,
                outside: c.outside,
            });
            out.push(Group { size, copies: copies.collect() });
        }
    }
    out
}

/// The smallest one stays: a file with its own place and its own name, then the oldest.
fn keep_order(path: &str, modified: i64) -> (bool, bool, i64, usize, String) {
    let folded = text::fold(path);
    let (folder, name) = folded.rsplit_once('\\').unwrap_or(("", &folded));
    let loose = folder.split('\\').any(|f| matches!(f, "temp" | "tmp" | "$recycle.bin"))
        || matches!(folder.rsplit('\\').next(), Some("downloads" | "desktop"));
    (loose, is_marked_copy(name), modified, path.len(), folded)
}

/// `report (1).pdf`, `report - Copy.pdf`, `copy of report.pdf`.
fn is_marked_copy(folded: &str) -> bool {
    let stem = folded.rsplit_once('.').map_or(folded, |(stem, _)| stem).trim_end();
    let numbered = stem.strip_suffix(')').and_then(|s| s.rsplit_once('(')).is_some_and(|(before, n)| {
        !before.trim().is_empty() && (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
    });
    // "Report - Copy (2)"
    let plain = if numbered { stem.rsplit_once('(').map_or(stem, |p| p.0).trim_end() } else { stem };
    numbered || plain.ends_with(" - copy") || plain.starts_with("copy of ") || plain == "copy"
}

/// A row of the list, and where its group begins.
pub struct Shown {
    pub hits: Vec<Ranked>,
    /// For the first row of each group: its number of copies, and how many of them stay.
    pub firsts: HashMap<usize, (usize, usize)>,
}

/// What is still there of `found`. `matching`: only groups with one of these.
pub fn rows(core: &Core, found: &Found, matching: Option<&HashSet<StableId>>) -> Shown {
    let record = |id: &StableId| Some(core.engine.lookup_id(*id)?.record);
    let wanted = |id: &StableId| matching.is_none_or(|m| m.contains(id));
    let row = |record: RecordRef| Ranked { record, score: 0 };
    let mut out = Shown { hits: Vec::new(), firsts: HashMap::new() };
    for group in &found.groups {
        if !group.copies.iter().any(|c| wanted(&c.id)) {
            continue;
        }
        let there: Vec<(RecordRef, &Copy)> =
            group.copies.iter().filter_map(|c| Some((record(&c.id)?, c))).collect();
        if there.len() > 1 && there.iter().any(|(_, c)| !c.outside) {
            let stay = stay(there.iter().map(|(_, c)| *c));
            out.firsts.insert(out.hits.len(), (there.len(), stay));
            out.hits.extend(there.into_iter().map(|(r, _)| row(r)));
        }
    }
    out.hits.extend(found.empty.iter().filter(|id| wanted(id)).filter_map(record).map(row));
    out
}

/// Which of `items` may go: not the last file with its content, none that changed since
/// it was compared, and nothing empty that has got something in it. Looks at the disk.
pub fn may_go(found: &Found, items: Vec<Item>) -> (Vec<Item>, usize) {
    let all = items.len();
    let chosen: HashSet<StableId> = items.iter().filter_map(Item::id).collect();
    let empty: HashSet<StableId> = found.empty.iter().copied().collect();
    let has_nothing = |path: &Path| content::is_empty_folder(path) || content::is_empty_file(path);
    let mut fine = HashSet::new();
    for group in &found.groups {
        let (go, stay): (Vec<&Copy>, Vec<&Copy>) = group.copies.iter().partition(|c| chosen.contains(&c.id));
        let same = |c: &&Copy| content::stamp(&c.path) == Some(c.stamp);
        if !go.is_empty() && stay.iter().any(same) {
            fine.extend(go.into_iter().filter(same).map(|c| c.id));
        }
    }
    let goes = |item: &Item| {
        let (Some(id), Some(path)) = (item.id(), item.path()) else { return false };
        fine.contains(&id) || empty.contains(&id) && has_nothing(path)
    };
    let items: Vec<Item> = items.into_iter().filter(goes).collect();
    let left = all - items.len();
    (items, left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::Kind;

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("fynder-tidy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp folder");
        Temp(dir)
    }

    fn id(file: u64) -> StableId {
        StableId { volume: 1, file }
    }

    fn candidates(dir: &Path, files: &[(&str, &[u8])]) -> Vec<Candidate> {
        let one = |(i, (name, content)): (usize, &(&str, &[u8]))| {
            let path = dir.join(name);
            std::fs::write(&path, content).expect("write");
            Candidate {
                id: id(i as u64),
                path: path.to_string_lossy().into_owned(),
                size: content.len() as u64,
                modified: 100,
                outside: false,
            }
        };
        files.iter().enumerate().map(one).collect()
    }

    fn item(c: &Copy) -> Item {
        let name = c.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Item::new(Kind::Path { path: c.path.clone(), is_dir: false, id: Some(c.id) }, name, "")
    }

    #[test]
    fn only_the_same_content_is_a_duplicate() {
        let dir = folder("find");
        let big = vec![1u8; 400_000];
        let mut middle = big.clone();
        middle[200_000] = 2;
        let files: [(&str, &[u8]); 7] = [
            ("report (1).pdf", b"same"),
            ("report.pdf", b"same"),
            ("other.pdf", b"diff"),
            ("alone.txt", b"longer than the rest"),
            ("big.bin", &big),
            ("big copy.bin", &big),
            ("big middle.bin", &middle),
        ];
        let mut list = candidates(&dir.0, &files);
        // Another name for the same file frees nothing.
        std::fs::hard_link(dir.0.join("report.pdf"), dir.0.join("link.pdf")).expect("link");
        let link = dir.0.join("link.pdf").to_string_lossy().into_owned();
        list.push(Candidate { id: id(9), path: link, size: 4, modified: 1, outside: false });
        let mut last = Progress::default();
        let found = duplicates(list, &CancelToken::never(), |p| last = p);
        assert_eq!(last.read, last.total);
        let names: Vec<Vec<String>> =
            found.groups.iter().map(|g| g.copies.iter().map(|c| item(c).name.clone()).collect()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert_eq!(names[0].len(), 2, "the largest first: {names:?}");
        assert!(names[0].iter().all(|n| n.starts_with("big") && !n.contains("middle")));
        assert_eq!(names[1].len(), 2);
        assert_eq!(names[1][1], "report (1).pdf", "the marked copy is the one that goes");
        assert_eq!(found.freed(), 400_004);
    }

    #[test]
    fn what_is_outside_of_the_folder_stays() {
        let dir = folder("folder");
        let files: [(&str, &[u8]); 7] = [
            ("in.txt", b"same"),
            ("in 2.txt", b"same"),
            ("out.txt", b"same"),
            ("out 2.txt", b"same"),
            ("twice.txt", b"both in here"),
            ("twice 2.txt", b"both in here"),
            ("alone.txt", b"in here once"),
        ];
        let mut list = candidates(&dir.0, &files);
        list.extend(candidates(&dir.0, &[("not a.txt", b"elsewhere"), ("not b.txt", b"elsewhere")]));
        for (i, c) in list.iter_mut().enumerate() {
            (c.id, c.outside) = (id(i as u64), matches!(i, 2 | 3 | 7 | 8));
        }
        let found = duplicates(list, &CancelToken::never(), |_| {});
        assert_eq!(found.groups.len(), 2, "copies that are only elsewhere are not shown");
        let of = |size: u64| found.groups.iter().find(|g| g.size == size).expect("group");
        let outside: Vec<bool> = of(4).copies.iter().map(|c| c.outside).collect();
        assert_eq!(outside, [true, true, false, false], "those that stay go first");
        assert_eq!((stay(of(4).copies.iter()), stay(of(12).copies.iter())), (2, 1));
        assert_eq!(found.freed(), 2 * 4 + 12);
        // Once nothing of it is in the folder any more, the rest is nobody's business here.
        let gone = of(4).copies[2..].iter().map(|c| c.id).collect();
        assert_eq!(found.without(&gone).groups.len(), 1);
    }

    #[test]
    fn the_last_copy_and_changed_files_stay() {
        let dir = folder("go");
        let list = candidates(&dir.0, &[("a.txt", b"same"), ("b.txt", b"same"), ("c.txt", b"same")]);
        let found = duplicates(list, &CancelToken::never(), |_| {});
        let all: Vec<Item> = found.groups[0].copies.iter().map(item).collect();
        assert_eq!(all.len(), 3);
        let go = |items: &[Item]| may_go(&found, items.to_vec());
        assert_eq!(go(&all).0.len(), 0, "never all of them");
        assert_eq!((go(&all[1..]).0.len(), go(&all[1..]).1), (2, 0));
        // The one that stays has something else in it now: the others are the last ones.
        std::fs::write(all[0].path().expect("path"), "something else").expect("write");
        assert_eq!(go(&all[1..]).0.len(), 0);
        std::fs::remove_file(all[0].path().expect("path")).expect("remove");
        assert_eq!(go(&all[1..]).0.len(), 0);
        assert_eq!(go(&all[2..]).0.len(), 1, "one with the same content is still there");
        std::fs::write(all[2].path().expect("path"), "changed").expect("write");
        assert_eq!(go(&all[2..]), (Vec::new(), 1));
        // One alone is no duplicate any more.
        let gone = |ids: &[usize]| ids.iter().map(|&i| found.groups[0].copies[i].id).collect();
        assert_eq!(found.without(&gone(&[1])).groups[0].copies.len(), 2);
        assert!(found.without(&gone(&[1, 2])).groups.is_empty());
    }

    #[test]
    fn only_what_is_empty_goes() {
        let dir = folder("empty");
        let list = candidates(&dir.0, &[("a.txt", b""), ("b.txt", b"text"), ("c.txt", b"")]);
        let copies: Vec<Copy> = [&list[0], &list[2]]
            .map(|c| Copy {
                id: c.id,
                path: c.path.clone().into(),
                stamp: content::stamp(Path::new(&c.path)).unwrap(),
                outside: false,
            })
            .into();
        let mut last = Progress::default();
        let found = empty(list, &CancelToken::never(), |p| last = p, content::is_empty_file);
        assert_eq!((found.empty.as_slice(), last.read, last.total), (&[id(0), id(2)][..], 3, 3));
        let items: Vec<Item> = copies.iter().map(item).collect();
        assert_eq!(may_go(&found, items.clone()).0.len(), 2);
        // Something was written into it since.
        std::fs::write(items[0].path().expect("path"), "x").expect("write");
        assert_eq!(may_go(&found, items), (vec![item(&copies[1])], 1));
        assert!(found.is_empties());
        assert_eq!(found.without(&HashSet::from([id(0)])).empty, [id(2)]);
    }

    #[test]
    fn files_that_are_empty_on_purpose_stay_out() {
        for yes in [".gitkeep", ".nomedia", "__init__.py", "py.typed", "cargo.lock", "build.stamp"] {
            assert!(is_a_sign(yes), "{yes}");
        }
        for no in ["report.pdf", "new text document.txt", "init.py", "keep", "lock.txt"] {
            assert!(!is_a_sign(no), "{no}");
        }
        assert_eq!(file_name(r"D:\Work\A.TXT"), "a.txt");
    }

    #[test]
    fn a_stopped_search_finds_nothing_wrong() {
        let dir = folder("stop");
        let list = candidates(&dir.0, &[("a.txt", b"same"), ("b.txt", b"same")]);
        let source = search_core::cancel::CancelSource::default();
        let token = source.next();
        source.next();
        assert!(duplicates(list, &token, |_| {}).groups.is_empty());
    }

    #[test]
    fn the_file_with_its_own_place_and_name_stays() {
        let best = |list: &[(&'static str, i64)]| {
            list.iter().min_by_key(|(p, m)| keep_order(p, *m)).map(|(p, _)| *p).expect("one")
        };
        assert_eq!(best(&[(r"C:\Users\me\Downloads\a.pdf", 1), (r"D:\Work\a.pdf", 9)]), r"D:\Work\a.pdf");
        assert_eq!(best(&[(r"D:\Work\a (2).pdf", 1), (r"D:\Work\a.pdf", 9)]), r"D:\Work\a.pdf");
        assert_eq!(best(&[(r"D:\Old\a.pdf", 1), (r"D:\Work\a.pdf", 9)]), r"D:\Old\a.pdf");
        for yes in ["a (1).txt", "a - copy.txt", "a - copy (2).txt", "copy of a.txt"] {
            assert!(is_marked_copy(yes), "{yes}");
        }
        for no in ["a.txt", "report (2024).txt", "copyright.txt", "(1).txt", "hardcopy.txt"] {
            assert!(!is_marked_copy(no), "{no}");
        }
    }

    #[test]
    fn programs_are_left_alone() {
        let theirs = vec![r"c:\windows".to_string()];
        assert!(is_theirs(r"c:\windows\a.dll", &theirs));
        assert!(!is_theirs(r"c:\windows.old\a.dll", &theirs));
        let left = |scope| unless_chosen(theirs.clone(), &scope).len();
        assert_eq!(left(Scope::Dir(r"C:\Windows\Temp".into())), 0);
        assert_eq!(
            (left(Scope::Dir(r"C:\Users".into())), left(Scope::Drive('C')), left(Scope::Global)),
            (1, 1, 1)
        );
    }
}
