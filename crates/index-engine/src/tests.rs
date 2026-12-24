//! The engine against a naive reference model, plus end-to-end runs with a scripted provider.
use crate::base::{self, Meta};
use crate::builder::Collector;
use crate::engine::{Engine, ScopeStatus, VolumeState};
use crate::persist::Store;
use crate::provider::*;
use crate::rescan::{Compare, Scanned};
use crate::rules::Rules;
use crate::search::{run, SearchOptions, SortKey, Target};
use crate::state::State;
use parking_lot::RwLock;
use search_core::parser::{parse, ParseContext};
use search_core::{flags, CancelToken, Query, StableId};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ROOT: u64 = 5;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> TempDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("fynder-engine-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn volume(root: &str, key: u64) -> VolumeInfo {
    VolumeInfo {
        key,
        root: root.into(),
        root_id: ROOT,
        label: String::new(),
        file_system: "NTFS".into(),
        removable: false,
        network: false,
    }
}

fn entry(id: u64, parent: u64, name: &str, dir: bool) -> OwnedEntry {
    OwnedEntry {
        id,
        parent,
        name: name.encode_utf16().collect(),
        size: Some(id * 10),
        modified: Some(1_000_000 + id as i64),
        flags: if dir { flags::DIR } else { 0 },
    }
}

fn collect(entries: impl IntoIterator<Item = OwnedEntry>) -> Collector {
    let mut c = Collector::default();
    for e in entries {
        push(&mut c, &e);
    }
    c
}

fn push(sink: &mut dyn EntrySink, e: &OwnedEntry) {
    sink.push(RawEntry {
        id: e.id,
        parent: e.parent,
        name: &e.name,
        size: e.size,
        modified: e.modified,
        flags: e.flags,
    });
}

fn build(dir: &TempDir, seq: u32, c: Collector, rules: &Rules) -> State {
    let meta = Meta { key: 1, root_id: ROOT, cursor: None, built: 0, rules: rules.hash };
    let b = c.write(&dir.0.join(format!("{seq}.idx")), &meta, rules, true).unwrap();
    assert!(b.verify());
    State::new(volume("E:", 1), Arc::new(b), rules.clone(), 1)
}

fn query(text: &str) -> Query {
    parse(text, &ParseContext::default()).unwrap()
}

fn paths(st: &State, found: &[crate::search::Ranked]) -> Vec<String> {
    let v = st.base.view();
    let path = |i| String::from_utf8(st.rel_path(&v, i).expect("result without a path").0).unwrap();
    found.iter().map(|r| path(r.record.index)).collect()
}

fn find(st: &State, text: &str, dirs: Vec<u32>, opts: &SearchOptions) -> (Vec<String>, usize) {
    let found = run(&[Target { slot: 0, state: st, dirs }], &query(text), opts, &CancelToken::never());
    (paths(st, &found.hits), found.total)
}

fn all() -> SearchOptions {
    SearchOptions { limit: usize::MAX, fuzzy: false, ..Default::default() }
}

/// What the index should contain: id -> (parent, name, is folder).
#[derive(Clone, Default)]
struct Model(BTreeMap<u64, (u64, String, bool)>);

impl Model {
    fn path(&self, id: u64) -> String {
        if id == ROOT {
            return String::new();
        }
        let (parent, name, _) = &self.0[&id];
        format!("{}\\{name}", self.path(*parent))
    }
    fn below(&self, id: u64, dir: u64) -> bool {
        id == dir || (id != ROOT && self.below(self.0[&id].0, dir))
    }
    fn dirs(&self) -> Vec<u64> {
        let mut d: Vec<u64> = self.0.iter().filter(|(_, e)| e.2).map(|(id, _)| *id).collect();
        d.push(ROOT);
        d
    }
    fn paths(&self) -> BTreeSet<String> {
        self.0.keys().map(|&id| self.path(id)).collect()
    }
    fn entries(&self) -> Vec<OwnedEntry> {
        self.0.iter().map(|(&id, (p, n, d))| entry(id, *p, n, *d)).collect()
    }
}

fn name(r: &mut Rng) -> String {
    const WORDS: [&str; 10] =
        ["report", "Budget", "src", "main", "Übung", "日本", "a", "node", "Read Me", "x1"];
    const ENDS: [&str; 6] = ["", ".txt", ".rs", ".tar.gz", ".PDF", "-old"];
    format!("{}{}{}", WORDS[r.below(10)], r.below(200), ENDS[r.below(6)])
}

/// A name that is not taken in the folder, as on a real file system.
fn free_name(m: &Model, r: &mut Rng, parent: u64) -> String {
    loop {
        let n = name(r);
        let taken = |e: &(u64, String, bool)| e.0 == parent && e.1.to_lowercase() == n.to_lowercase();
        if !m.0.values().any(taken) {
            return n;
        }
    }
}

/// Applies one random change to the model and returns what a provider would report.
fn mutate(m: &mut Model, r: &mut Rng, next_id: &mut u64) -> Vec<Change> {
    let ids: Vec<u64> = m.0.keys().copied().collect();
    let dirs = m.dirs();
    let into = dirs[r.below(dirs.len())];
    let upsert = |m: &Model, id: u64| {
        let (p, n, d) = &m.0[&id];
        Change::Upsert(entry(id, *p, n, *d))
    };
    match r.below(10) {
        0..=3 => {
            let id = *next_id;
            *next_id += 1;
            let n = free_name(m, r, into);
            m.0.insert(id, (into, n, r.chance(35)));
            vec![upsert(m, id)]
        }
        4..=6 if !ids.is_empty() => {
            // Rename or move, never into itself.
            let id = ids[r.below(ids.len())];
            let to = if r.chance(50) || m.below(into, id) { m.0[&id].0 } else { into };
            let n = free_name(m, r, to);
            let e = m.0.get_mut(&id).unwrap();
            (e.0, e.1) = (to, n);
            vec![upsert(m, id)]
        }
        7 if !ids.is_empty() => vec![upsert(m, ids[r.below(ids.len())])],
        _ if !ids.is_empty() => {
            let id = ids[r.below(ids.len())];
            let gone: Vec<u64> = ids.iter().copied().filter(|&i| m.below(i, id)).collect();
            for g in &gone {
                m.0.remove(g);
            }
            if r.chance(50) {
                // Like the journal: children first.
                gone.iter()
                    .rev()
                    .filter(|&&g| g != id)
                    .map(|&g| Change::Delete(g))
                    .chain([Change::Delete(id)])
                    .collect()
            } else {
                vec![Change::Delete(id)]
            }
        }
        _ => Vec::new(),
    }
}

fn state_paths(st: &State) -> BTreeSet<String> {
    let v = st.base.view();
    let nodes = (1..st.n()).filter(|&i| !st.is_dead(i));
    let slots = (0..st.slots.len()).filter(|&s| st.slots[s].alive).map(|s| st.n() + s as u32);
    let list: Vec<String> = nodes
        .chain(slots)
        .map(|i| String::from_utf8(st.rel_path(&v, i).expect("live record without a path").0).unwrap())
        .collect();
    assert_eq!(list.len(), st.live(), "live count");
    list.into_iter().collect()
}

fn check(st: &State, m: &Model, r: &mut Rng) {
    assert_eq!(state_paths(st), m.paths());
    let v = st.base.view();
    let model = |keep: &dyn Fn(u64, &str) -> bool| -> BTreeSet<String> {
        m.0.keys().filter(|&&id| keep(id, &m.0[&id].1.to_lowercase())).map(|&id| m.path(id)).collect()
    };
    let run = |text: &str, dirs: Vec<u32>| {
        let (list, total) = find(st, text, dirs, &all());
        let set: BTreeSet<String> = list.iter().cloned().collect();
        assert_eq!((set.len(), total), (list.len(), list.len()), "duplicates for {text:?}");
        set
    };
    // Single words, everywhere and below a random folder.
    for word in ["report", "a", "übung", "日本", "1.t", "read me"] {
        let quoted = format!("\"{word}\"");
        assert_eq!(run(&quoted, vec![0]), model(&|_, n| n.contains(word)), "{word}");
        let dirs = m.dirs();
        let dir = dirs[r.below(dirs.len())];
        let node = st.node_by_id(&v, dir).unwrap();
        let original = st.slot(node).map_or(node, |s| if s.base == base::NONE { node } else { s.base });
        let mut want = model(&|id, n| n.contains(word) && m.below(id, dir));
        assert_eq!(run(&quoted, vec![original]), want, "{word} below {}", m.path(dir));
        // The same through path lookup, unless another folder has the same path.
        let path = m.path(dir).to_lowercase();
        if dirs.iter().filter(|&&d| m.path(d).to_lowercase() == path).count() == 1 {
            let comps = crate::rules::components_below("E:", &format!("E:{path}")).unwrap();
            if let Some(n) = st.lookup(&v, &comps) {
                want.retain(|p| p.to_lowercase().starts_with(&path));
                assert_eq!(run(&quoted, vec![n]), want);
            }
        }
    }
    // Two words: each in the name or in a parent folder, at least one in the name.
    let both = model(&|id, n| {
        let path = m.path(id).to_lowercase();
        let hit = |w: &str| path.split('\\').any(|c| c.contains(w));
        hit("report") && hit("main") && (n.contains("report") || n.contains("main"))
    });
    assert_eq!(run("report main", vec![0]), both);
    // Filters.
    let ext = |n: &str, e: &str| n.ends_with(&format!(".{e}"));
    assert_eq!(run("ext:pdf;rs", vec![0]), model(&|id, n| !m.0[&id].2 && (ext(n, "pdf") || ext(n, "rs"))));
    assert_eq!(run("ext:tar.gz", vec![0]), model(&|id, n| !m.0[&id].2 && ext(n, "tar.gz")));
    assert_eq!(
        run("-ext:txt file:", vec![0]),
        model(&|id, n| !m.0[&id].2 && !ext(n, "txt")),
        "negative extension"
    );
    assert_eq!(run("folder: -old", vec![0]), model(&|id, n| m.0[&id].2 && !n.contains("old")));
    assert_eq!(run("src*1?.rs", vec![0]), {
        let ok = |n: &str| search_core::matcher::glob_match("src*1?.rs".as_bytes(), n.as_bytes());
        model(&|_, n| ok(n))
    });
    assert_eq!(run("size:<=5000b", vec![0]), model(&|id, _| !m.0[&id].2 && id * 10 <= 5000));
    // `src\report`: a parent folder contains "src", the name "report".
    assert_eq!(
        run("src\\report", vec![0]),
        model(&|id, n| {
            let path = m.path(id).to_lowercase();
            let mut comps: Vec<&str> = path.split('\\').collect();
            comps.pop();
            n.contains("report") && comps.iter().any(|c| c.contains("src"))
        })
    );
}

#[test]
fn random_changes_match_the_reference_model() {
    let dir = TempDir::new();
    for seed in 1..=60u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let (mut m, mut next_id) = (Model::default(), 100);
        for _ in 0..r.below(250) {
            mutate(&mut m, &mut r, &mut next_id);
        }
        let rules = Rules::default();
        let mut entries = m.entries();
        for i in (1..entries.len()).rev() {
            entries.swap(i, r.below(i + 1)); // parents may come after children
        }
        let mut st = build(&dir, seed as u32, collect(entries), &rules);
        check(&st, &m, &mut r);
        for round in 0..6 {
            for _ in 0..r.below(60) {
                for c in mutate(&mut m, &mut r, &mut next_id) {
                    st.apply(c, &mut Vec::new());
                }
            }
            check(&st, &m, &mut r);
            // The delta file must recreate the same state on a fresh copy of the base...
            let again = reloaded(&dir, &st);
            assert_eq!(records(&again), records(&st), "delta reload, seed {seed}");
            // ... and so must a compaction.
            if round == 3 {
                let mut c = Collector::default();
                st.export(&mut c);
                st = build(&dir, 1000 + seed as u32, c, &rules);
                check(&st, &m, &mut r);
            }
        }
    }
}

#[test]
fn orphans_cycles_and_exclusions_are_left_out() {
    let dir = TempDir::new();
    let ex = Exclusions { paths: vec![r"E:\Keep\Secret".into()], names: vec!["Node_Modules".into()] };
    let rules = Rules::new("E:", &ex, &[r"E:\keep\docs".into()], &[]);
    let st = build(
        &dir,
        1,
        collect([
            entry(10, ROOT, "Keep", true),
            entry(11, 10, "Secret", true),
            entry(12, 11, "hidden.txt", false),
            entry(13, 10, "node_modules", true),
            entry(14, 13, "x.js", false),
            entry(15, 10, "Docs", true),
            entry(16, 15, "a.txt", false),
            entry(20, 999, "orphan.txt", false),
            entry(30, 31, "loop-a", true),
            entry(31, 30, "loop-b", true),
        ]),
        &rules,
    );
    let want: BTreeSet<String> = [r"\Keep", r"\Keep\Docs", r"\Keep\Docs\a.txt"].map(String::from).into();
    assert_eq!(state_paths(&st), want);
    let v = st.base.view();
    let bias = |id| st.bias(&v, st.node_by_id(&v, id).unwrap());
    assert!(bias(16) > bias(10), "a priority folder lifts its content");

    // The same rules hold for live changes.
    let mut st = st;
    st.apply(Change::Upsert(entry(40, 10, "NODE_modules", true)), &mut Vec::new());
    st.apply(Change::Upsert(entry(41, 40, "y.js", false)), &mut Vec::new());
    st.apply(Change::Upsert(entry(42, 10, "secret", true)), &mut Vec::new());
    assert_eq!(state_paths(&st), want);
    // Renaming an indexed folder to an excluded name removes it with its content.
    st.apply(Change::Upsert(entry(15, 10, "node_modules", true)), &mut Vec::new());
    assert_eq!(state_paths(&st), BTreeSet::from([r"\Keep".to_string()]));
}

#[test]
fn hard_links_and_path_changes() {
    let dir = TempDir::new();
    let mut st = build(
        &dir,
        1,
        collect([
            entry(10, ROOT, "A", true),
            entry(11, ROOT, "B", true),
            entry(20, 10, "one.txt", false),
            entry(20, 11, "two.txt", false),
        ]),
        &Rules::default(),
    );
    let set = |list: &[&str]| -> BTreeSet<String> { list.iter().map(|s| s.to_string()).collect() };
    assert_eq!(state_paths(&st), set(&[r"\A", r"\B", r"\A\one.txt", r"\B\two.txt"]));
    st.apply(Change::Upsert(entry(20, 10, "three.txt", false)), &mut Vec::new());
    assert_eq!(state_paths(&st), set(&[r"\A", r"\B", r"\A\one.txt", r"\B\two.txt", r"\A\three.txt"]));
    st.apply(Change::Delete(20), &mut Vec::new());
    assert_eq!(state_paths(&st), set(&[r"\A", r"\B"]));

    let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let at = |p: &str, id: u64, dir: bool| Change::UpsertPath {
        path: wide(p),
        entry: entry(id, 0, p.rsplit('\\').next().unwrap(), dir),
    };
    let mut new = Vec::new();
    st.apply(at(r"A\new", 50, true), &mut new);
    st.apply(at(r"a\NEW\f.txt", 51, false), &mut new);
    st.apply(at(r"missing\f.txt", 52, false), &mut new);
    assert_eq!(new.len(), 1, "one new folder to list");
    assert_eq!(state_paths(&st), set(&[r"\A", r"\B", r"\A\new", r"\A\new\f.txt"]));
    // Deleted and created again under another id.
    st.apply(at(r"A\new\f.txt", 60, false), &mut new);
    assert_eq!(state_paths(&st), set(&[r"\A", r"\B", r"\A\new", r"\A\new\f.txt"]));
    st.apply(Change::DeletePath { path: wide(r"A\new") }, &mut new);
    assert_eq!(state_paths(&st), set(&[r"\A", r"\B"]));
}

#[test]
fn ranking_boosts_fuzzy_and_sorting() {
    let dir = TempDir::new();
    let names = ["repo", "repo.txt", "repository", "my-repo", "myrepo", "Visual Studio Code.lnk"];
    let mut list = vec![
        entry(10, ROOT, "p", true),
        entry(11, 10, "node_modules", true),
        entry(12, 11, "repo.js", false),
    ];
    list.extend(names.iter().enumerate().map(|(i, n)| entry(20 + i as u64, 10, n, false)));
    let st = build(&dir, 1, collect(list), &Rules::default());
    let top = |text: &str, opts: &SearchOptions| {
        let (p, total) = find(&st, text, vec![0], opts);
        (p.iter().map(|p| p.rsplit('\\').next().unwrap().to_string()).collect::<Vec<_>>(), total)
    };
    let opts = SearchOptions::default();
    let (order, total) = top("repo", &opts);
    assert_eq!(total, 6);
    assert_eq!(order, ["repo", "repo.txt", "repo.js", "repository", "my-repo", "myrepo"]);

    // The full bonus lifts a word match over a prefix match, not over the exact one.
    let id = |file| StableId { volume: 1, file };
    let boosts = vec![(id(23), search_core::matcher::MAX_BONUS)];
    let boosted = SearchOptions { boosts, ..Default::default() };
    let (order, total) = top("repo", &boosted);
    assert_eq!((order[0].as_str(), total), ("repo", 6));
    assert!(order.iter().position(|n| n == "my-repo") < order.iter().position(|n| n == "repository"));

    assert_eq!(top("vsc", &opts), (vec!["Visual Studio Code.lnk".to_string()], 1));
    assert_eq!(top("vsc", &SearchOptions { fuzzy: false, ..Default::default() }).1, 0);
    assert_eq!(top("\"vsc\"", &opts).1, 0, "a phrase is never fuzzy");

    let only = SearchOptions { only: Some(vec![id(24), id(21), id(24), id(777)]), ..Default::default() };
    assert_eq!(top("", &only).1, 2);
    assert_eq!(top("my", &only).0, ["myrepo"]);

    let by = |sort, descending| top("repo", &SearchOptions { sort, descending, ..Default::default() }).0;
    assert_eq!(by(SortKey::Name, false)[0], "my-repo");
    assert_eq!(by(SortKey::Size, true)[0], "myrepo");
    assert_eq!(by(SortKey::Modified, false)[0], "repo.js");
    assert_eq!(by(SortKey::Type, true)[0], "repo.txt");
    assert_eq!(by(SortKey::Folder, true)[0], "repo.js");
    // A small page still counts everything.
    let (page, total) = top("repo", &SearchOptions { limit: 2, ..Default::default() });
    assert_eq!((page, total), (vec!["repo".to_string(), "repo.txt".to_string()], 6));
}

#[test]
fn damaged_snapshots_are_refused_or_harmless() {
    let dir = TempDir::new();
    let mut r = Rng(77);
    let (mut m, mut next_id) = (Model::default(), 100);
    for _ in 0..200 {
        mutate(&mut m, &mut r, &mut next_id);
    }
    let st = build(&dir, 1, collect(m.entries()), &Rules::default());
    let good = std::fs::read(dir.0.join("1.idx")).unwrap();
    drop(st);
    for round in 0..400 {
        let mut bad = good.clone();
        let from = if round % 2 == 0 { 0 } else { 384 };
        for _ in 0..1 + r.below(20) {
            let at = from + r.below(bad.len() - from);
            bad[at] = r.next() as u8;
        }
        if round % 5 == 0 {
            bad.truncate(r.below(bad.len()));
        }
        let path = dir.0.join(format!("bad{round}.idx"));
        std::fs::write(&path, &bad).unwrap();
        let Ok(b) = base::Base::open(&path) else { continue };
        let intact = b.verify(); // the damage may have hit padding only
                                 // Before the check has finished it may already answer: wrong names are fine, panics are not.
        let st = State::new(volume("E:", 1), Arc::new(b), Rules::default(), 1);
        let v = st.base.view();
        if intact {
            assert_eq!(state_paths(&st), m.paths());
        }
        for q in ["report", "a", "ext:rs", "src\\report", "report main"] {
            let found = run(
                &[Target { slot: 0, state: &st, dirs: vec![0] }],
                &query(q),
                &all(),
                &CancelToken::never(),
            );
            found.hits.iter().for_each(|h| drop(st.rel_path(&v, h.record.index)));
        }
    }
}

// ---- engine ------------------------------------------------------------------------------------

/// A provider driven by the test.
#[derive(Default)]
struct Script {
    entries: Vec<OwnedEntry>,
    /// (position, change); a poll returns everything after its cursor.
    log: Vec<Change>,
    scans: u32,
    offline: bool,
    lost: bool,
    /// Added to the journal id: the journal was created anew.
    recreated: u64,
    /// A scan stops after this many entries and says that it is not complete.
    partial: Option<usize>,
    /// What each scan was told about being in the background.
    quiet: Vec<bool>,
    /// A scan waits while this is set, and is cut short if its token is cancelled.
    hold: bool,
    /// Listing a folder does not end until it is cancelled; `reading` says that one has begun.
    slow_folder: bool,
    reading: bool,
    /// The next poll returns at once: with an error, or with nothing.
    error: bool,
    nothing: bool,
}

struct Fake {
    info: VolumeInfo,
    script: Arc<parking_lot::Mutex<Script>>,
    journal: bool,
}

impl Provider for Fake {
    fn info(&self) -> &VolumeInfo {
        &self.info
    }
    fn scan(
        &mut self,
        sink: &mut dyn EntrySink,
        progress: &dyn Fn(u64),
        cancel: &CancelToken,
    ) -> io::Result<ScanOutcome> {
        self.script.lock().scans += 1;
        while self.script.lock().hold {
            if cancel.is_cancelled() {
                return Ok(ScanOutcome { cursor: None, complete: false, skipped: 0 });
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let s = self.script.lock();
        let count = s.partial.unwrap_or(s.entries.len());
        s.entries.iter().take(count).for_each(|e| push(sink, e));
        progress(count as u64);
        let cursor = self.journal.then_some(Cursor { journal_id: 1 + s.recreated, next: s.log.len() as i64 });
        Ok(ScanOutcome { cursor, complete: s.partial.is_none(), skipped: 0 })
    }
    fn quiet(&mut self, checking_only: bool) {
        self.script.lock().quiet.push(checking_only);
    }
    fn poll(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome> {
        let until = Instant::now() + timeout;
        while Instant::now() < until && !cancel.is_cancelled() {
            let mut s = self.script.lock();
            if s.offline {
                return Ok(PollOutcome::Offline);
            }
            if std::mem::take(&mut s.error) {
                return Err(io::Error::other("scripted"));
            }
            if std::mem::take(&mut s.nothing) {
                return Ok(PollOutcome::Ok);
            }
            if std::mem::take(&mut s.lost) || (self.journal && cursor.journal_id != 1 + s.recreated) {
                return Ok(PollOutcome::Lost);
            }
            let from = (cursor.next as usize).min(s.log.len());
            if from < s.log.len() {
                out.extend_from_slice(&s.log[from..]);
                cursor.next = s.log.len() as i64;
                return Ok(PollOutcome::Ok);
            }
            drop(s);
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(PollOutcome::Ok)
    }
    fn scan_folder(
        &mut self,
        path: &[u16],
        id: FileId,
        sink: &mut dyn EntrySink,
        cancel: &CancelToken,
    ) -> io::Result<()> {
        while self.script.lock().slow_folder && !cancel.is_cancelled() {
            self.script.lock().reading = true;
            std::thread::sleep(Duration::from_millis(2));
        }
        if cancel.is_cancelled() {
            return Ok(());
        }
        let path = String::from_utf16_lossy(path);
        if path.ends_with("moved-in") || path.ends_with("reopened") {
            push(sink, &entry(901, id, "came-along.txt", false));
        }
        Ok(())
    }
}

type Shared = Arc<parking_lot::Mutex<Script>>;

fn engine(dir: &TempDir) -> Engine {
    let config = EngineConfig {
        data_dir: dir.0.clone(),
        exclusions: Exclusions::default(),
        high_priority: Vec::new(),
        low_priority: Vec::new(),
        search_threads: 2,
    };
    Engine::new(config, |_| {}).unwrap()
}

fn add(e: &Engine, root: &str, key: u64, script: &Shared, journal: bool) -> u16 {
    e.add_volume(Box::new(Fake { info: volume(root, key), script: script.clone(), journal })).unwrap()
}

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < until, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn hits(e: &Engine, text: &str) -> Vec<String> {
    let r = e.search(&query(text), &SearchOptions::default(), &CancelToken::never());
    e.resolve_all(&r.hits).into_iter().map(|h| h.path).collect()
}

fn script(entries: impl IntoIterator<Item = OwnedEntry>) -> Shared {
    Arc::new(parking_lot::Mutex::new(Script { entries: entries.into_iter().collect(), ..Default::default() }))
}

fn ready(e: &Engine, slot: u16) -> bool {
    e.status().iter().any(|s| s.slot == slot && s.state == VolumeState::Ready)
}

#[test]
fn a_drive_query_touches_only_that_drive() {
    let dir = TempDir::new();
    let (c, d) = (script([entry(10, ROOT, "repo-c", true)]), script([entry(10, ROOT, "repo-d", true)]));
    let nested = script([entry(10, ROOT, "repo-share", false)]);
    let e = engine(&dir);
    let slots =
        [add(&e, "C:", 1, &c, true), add(&e, "D:", 2, &d, true), add(&e, r"\\nas\media", 3, &nested, true)];
    wait("ready", || slots.iter().all(|&s| ready(&e, s)));
    let touched = |text: &str| {
        let r = e.search(&query(text), &SearchOptions::default(), &CancelToken::never());
        (r.touched, r.scope, r.total)
    };
    assert_eq!(touched("repo"), (slots.to_vec(), ScopeStatus::Ok, 3));
    assert_eq!(touched("D: repo"), (vec![slots[1]], ScopeStatus::Ok, 1));
    assert_eq!(touched(r"\\NAS\media repo"), (vec![slots[2]], ScopeStatus::Ok, 1));
    assert_eq!(touched("F: repo"), (vec![], ScopeStatus::NotIndexed, 0));
    assert_eq!(touched(r"C:\nowhere\ repo"), (vec![], ScopeStatus::NotIndexed, 0));
    let mut q = query("repo");
    q.within = vec![r"D:\repo-d".into(), r"C:\repo-c".into()];
    let r = e.search(&q, &SearchOptions::default(), &CancelToken::never());
    assert_eq!((r.touched.len(), r.total), (2, 2));
    q.scope = search_core::Scope::Drive('C');
    let r = e.search(&q, &SearchOptions::default(), &CancelToken::never());
    assert_eq!(r.touched, [slots[0]]);
}

#[test]
fn live_changes_restart_and_delta_file() {
    let dir = TempDir::new();
    let s = script([entry(10, ROOT, "docs", true), entry(11, 10, "alpha.txt", false)]);
    let e = engine(&dir);
    let slot = add(&e, "E:", 1, &s, true);
    wait("first scan", || hits(&e, "alpha") == [r"E:\docs\alpha.txt"]);
    let old = e.search(&query("alpha"), &SearchOptions::default(), &CancelToken::never()).hits[0].record;

    s.lock().log.push(Change::Upsert(entry(10, ROOT, "papers", true)));
    s.lock().log.push(Change::Upsert(entry(12, 10, "beta.txt", false)));
    s.lock().log.push(Change::Upsert(entry(900, 10, "moved-in", true)));
    wait("live update", || hits(&e, "came-along") == [r"E:\papers\moved-in\came-along.txt"]);
    assert_eq!(hits(&e, "alpha"), [r"E:\papers\alpha.txt"], "a renamed folder takes its files along");
    assert_eq!(e.lookup(r"e:\PAPERS\beta.txt").unwrap().id.file, 12);
    let id = |file| search_core::StableId { volume: 1, file };
    let path = |i| e.lookup_id(i).map(|h| h.path);
    assert_eq!(path(id(10)).as_deref(), Some(r"E:\papers"), "a renamed folder keeps its id");
    assert_eq!(path(id(11)).as_deref(), Some(r"E:\papers\alpha.txt"));
    assert_eq!(path(id(4242)), None);
    assert_eq!(path(search_core::StableId { volume: 2, file: 10 }), None);
    let listed: Vec<String> = e.list_folder(r"E:\papers", 10).iter().map(|h| h.name().into()).collect();
    assert_eq!(listed, ["moved-in", "alpha.txt", "beta.txt"]);
    assert_eq!(e.lookup("E:").unwrap().path, r"E:\");
    e.shutdown();
    drop(e);

    // Restart: the saved files answer without a scan, and later changes are replayed.
    s.lock().log.push(Change::Delete(12));
    let e = engine(&dir);
    add(&e, "E:", 1, &s, true);
    wait("restart", || hits(&e, "beta").is_empty() && !hits(&e, "alpha").is_empty());
    assert!(e.lookup_id(id(12)).is_none(), "deleted");
    assert_eq!(hits(&e, "came-along").len(), 1, "from the delta file");
    assert_eq!(s.lock().scans, 1);
    // A lost journal leads to a rescan, and old references stop resolving.
    s.lock().lost = true;
    wait("rescan", || s.lock().scans == 2 && hits(&e, "alpha") == [r"E:\docs\alpha.txt"]);
    assert!(e.resolve(old).is_none());

    // New exclusions rescan; the snapshot files of older generations are gone.
    e.configure(|c| c.exclusions.names.push("docs".into()));
    wait("exclusion", || hits(&e, "alpha").is_empty() && ready(&e, slot));
    let files = std::fs::read_dir(&dir.0).unwrap().count();
    assert_eq!(files, 1, "one snapshot is left");
    e.remove_volume(slot, true);
    assert!(e.lookup_id(id(10)).is_none(), "not loaded");
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn a_folder_read_cut_short_by_quitting_is_found_at_the_next_start() {
    let dir = TempDir::new();
    let (e, _, s) = one_volume(&dir, true);
    {
        let mut s = s.lock();
        s.slow_folder = true;
        s.log.push(Change::Upsert(entry(900, 10, "moved-in", true)));
        s.entries.push(entry(900, 10, "moved-in", true));
        s.entries.push(entry(901, 900, "came-along.txt", false));
    }
    wait("reading the folder", || s.lock().reading);
    e.shutdown();
    drop(e);
    s.lock().slow_folder = false;
    let e = engine(&dir);
    add(&e, "E:", 1, &s, true);
    wait("the rest", || hits(&e, "came-along").len() == 1);
    assert_eq!(scans(&s), 2);
}

#[test]
fn pause_offline_and_replacement_scan() {
    let dir = TempDir::new();
    let s = script([entry(11, ROOT, "alpha.txt", false)]);
    let e = engine(&dir);
    let slot = add(&e, "E:", 1, &s, true);
    let state = |want: VolumeState| e.status()[0].state == want;
    wait("ready", || state(VolumeState::Ready));
    e.pause(slot);
    wait("paused", || state(VolumeState::Paused));
    s.lock().log.push(Change::Upsert(entry(12, ROOT, "beta.txt", false)));
    std::thread::sleep(Duration::from_millis(40));
    assert!(hits(&e, "beta").is_empty(), "paused");
    e.resume(slot);
    wait("resumed", || hits(&e, "beta").len() == 1);

    s.lock().offline = true;
    s.lock().log.push(Change::Delete(4242));
    wait("offline", || state(VolumeState::Offline));
    assert_eq!(hits(&e, "alpha").len(), 1, "old data stays searchable");
    s.lock().offline = false;
    e.rebuild(slot);
    wait("rebuilt", || state(VolumeState::Ready) && s.lock().scans == 2);

    let scan = |fail: bool| -> crate::ScanFn {
        Box::new(move |sink, _, _| {
            push(sink, &entry(99, ROOT, "from-elsewhere.txt", false));
            if fail {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            Ok(ScanOutcome { cursor: Some(Cursor { journal_id: 1, next: 99 }), complete: true, skipped: 0 })
        })
    };
    e.scan_with(slot, scan(true));
    wait("refused", || matches!(e.status()[0].state, VolumeState::Failed(_)) || state(VolumeState::Ready));
    assert_eq!(hits(&e, "alpha").len(), 1, "a refused scan changes nothing");
    e.scan_with(slot, scan(false));
    wait("replaced", || hits(&e, "from-elsewhere").len() == 1);
}

#[test]
fn volumes_without_a_journal_rescan_after_restart() {
    let dir = TempDir::new();
    let s = script([entry(11, ROOT, "alpha.txt", false)]);
    let e = engine(&dir);
    let slot = add(&e, "E:", 1, &s, false);
    wait("scan", || ready(&e, slot));
    drop(e);
    s.lock().entries.push(entry(12, ROOT, "beta.txt", false));
    let e = engine(&dir);
    add(&e, "E:", 1, &s, false);
    wait("old data first, then a rescan", || hits(&e, "beta").len() == 1);
    assert_eq!(s.lock().scans, 2);
}

#[test]
fn the_content_of_unlisted_folders_is_dropped() {
    let dir = TempDir::new();
    let closed = |id, parent, name: &str| {
        let e = entry(id, parent, name, true);
        OwnedEntry { flags: e.flags | flags::UNLISTED, ..e }
    };
    // Children come before their parents.
    let list = [
        entry(17, 16, "deep.txt", false),
        entry(16, 15, "listable-below-closed", true),
        entry(15, 14, "again-below", true),
        closed(14, 12, "closed-in-closed"),
        entry(13, 12, "secret.txt", false),
        closed(12, 10, "closed"),
        entry(11, 10, "b.txt", false),
        entry(18, 10, "after", true),
        entry(19, 18, "c.txt", false),
        entry(10, ROOT, "users", true),
        closed(20, ROOT, "last"),
        entry(21, 20, "secret2.txt", false),
    ];
    let mut orders = vec![list.to_vec(), list.iter().rev().cloned().collect()];
    let mut r = Rng(99);
    for _ in 0..20 {
        let mut l = list.to_vec();
        for i in (1..l.len()).rev() {
            l.swap(i, r.below(i + 1));
        }
        orders.push(l);
    }
    let want: BTreeSet<String> =
        [r"\users", r"\users\b.txt", r"\users\closed", r"\users\after", r"\users\after\c.txt", r"\last"]
            .map(String::from)
            .into();
    for (i, l) in orders.into_iter().enumerate() {
        let st = build(&dir, i as u32 + 1, collect(l), &Rules::default());
        assert_eq!(state_paths(&st), want);
        let v = st.base.view();
        for node in 0..st.n() {
            assert_eq!(st.meta(&v, node).flags & flags::UNLISTED, 0, "the mark is not stored");
        }
        for secret in ["secret", "deep"] {
            assert!(find(&st, secret, vec![0], &all()).0.is_empty());
        }
    }
    for file in std::fs::read_dir(&dir.0).unwrap() {
        let bytes = std::fs::read(file.unwrap().path()).unwrap();
        assert!(!bytes.windows(6).any(|w| w == b"secret"), "nor are the names");
    }
}

#[test]
fn the_last_scan_command_wins() {
    let dir = TempDir::new();
    let s = script([entry(11, ROOT, "alpha.txt", false)]);
    let e = engine(&dir);
    let slot = add(&e, "E:", 1, &s, true);
    wait("ready", || ready(&e, slot));
    let done =
        || Ok(ScanOutcome { cursor: Some(Cursor { journal_id: 1, next: 0 }), complete: true, skipped: 0 });
    let other = |id: u64, name: &'static str| -> crate::ScanFn {
        Box::new(move |sink, _, _| {
            push(sink, &entry(id, ROOT, name, false));
            done()
        })
    };
    // Queues commands while the worker is busy with a scan, then lets it go on.
    let behind_a_scan = |queue: &dyn Fn()| {
        let (started, is_started) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        e.scan_with(
            slot,
            Box::new(move |sink, _, _| {
                push(sink, &entry(12, ROOT, "beta.txt", false));
                started.send(()).unwrap();
                released.recv().unwrap();
                done()
            }),
        );
        is_started.recv().unwrap();
        queue();
        release.send(()).unwrap();
    };
    behind_a_scan(&|| {
        e.scan_with(slot, other(99, "elevated.txt"));
        e.rebuild(slot);
    });
    wait("the volume's own scan", || s.lock().scans == 2 && hits(&e, "alpha").len() == 1);
    wait("ready again", || ready(&e, slot));
    assert!(hits(&e, "elevated").is_empty());

    behind_a_scan(&|| {
        e.rebuild(slot);
        e.scan_with(slot, other(99, "elevated.txt"));
        // Not a scan command: the scan that is due covers it.
        e.configure(|c| c.exclusions.names.push("node_modules".into()));
    });
    wait("the other scan", || hits(&e, "elevated").len() == 1);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(s.lock().scans, 2, "the rebuild was replaced");
    assert_eq!(hits(&e, "elevated").len(), 1);
}

fn status(e: &Engine) -> VolumeState {
    e.status()[0].state.clone()
}

/// An engine with one ready volume: `docs\alpha.txt`.
fn one_volume(dir: &TempDir, journal: bool) -> (Engine, u16, Shared) {
    let s = script([entry(10, ROOT, "docs", true), entry(11, 10, "alpha.txt", false)]);
    let e = engine(dir);
    let slot = add(&e, "E:", 1, &s, journal);
    wait("ready", || ready(&e, slot));
    (e, slot, s)
}

fn scans(s: &Shared) -> u32 {
    s.lock().scans
}

fn pause_for_a_moment(e: &Engine, slot: u16) {
    e.pause(slot);
    wait("paused", || status(e) == VolumeState::Paused);
}

#[test]
fn resume_and_unchanged_rules_leave_a_scan_running() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, true);
    s.lock().hold = true;
    e.rebuild(slot);
    wait("scanning", || scans(&s) == 2);
    e.resume(slot);
    e.configure(|_| {});
    std::thread::sleep(Duration::from_millis(50));
    s.lock().hold = false;
    wait("finished", || status(&e) == VolumeState::Ready);
    assert_eq!(scans(&s), 2);
}

#[test]
fn an_interrupted_rescan_runs_after_resume() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, true);
    s.lock().hold = true;
    e.configure(|c| c.exclusions.names.push("docs".into()));
    wait("rescanning", || scans(&s) == 2);
    pause_for_a_moment(&e, slot);
    s.lock().hold = false;
    e.resume(slot);
    wait("the exclusion applies", || scans(&s) == 3 && hits(&e, "alpha").is_empty() && ready(&e, slot));
}

#[test]
fn an_interrupted_replacement_scan_gives_way_to_the_own_scan() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, true);
    let (started, is_started) = std::sync::mpsc::channel();
    e.scan_with(
        slot,
        Box::new(move |_, _, cancel| {
            started.send(()).unwrap();
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(ScanOutcome { cursor: None, complete: false, skipped: 0 })
        }),
    );
    is_started.recv().unwrap();
    pause_for_a_moment(&e, slot);
    e.resume(slot);
    wait("own scan", || scans(&s) == 2 && ready(&e, slot));
}

#[test]
fn a_rebuild_does_not_end_a_pause() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, true);
    pause_for_a_moment(&e, slot);
    e.rebuild(slot);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!((status(&e), scans(&s)), (VolumeState::Paused, 1));
    e.resume(slot);
    wait("rebuilt", || scans(&s) == 2 && ready(&e, slot));
}

#[test]
fn a_command_does_not_cancel_the_scan_it_asked_for() {
    let dir = TempDir::new();
    let (e, slot, _) = one_volume(&dir, true);
    let (started, is_started) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    e.scan_with(
        slot,
        Box::new(move |_, _, _| {
            started.send(()).unwrap();
            released.recv().unwrap();
            Ok(ScanOutcome { cursor: None, complete: false, skipped: 0 })
        }),
    );
    is_started.recv().unwrap();
    // The next command is in the inbox long before it interrupts.
    e.stall_sends(slot, 300);
    let (told, was_cancelled) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            e.scan_with(
                slot,
                Box::new(move |_, _, cancel| {
                    std::thread::sleep(Duration::from_millis(500));
                    told.send(cancel.is_cancelled()).unwrap();
                    Ok(ScanOutcome { cursor: None, complete: true, skipped: 0 })
                }),
            );
        });
        std::thread::sleep(Duration::from_millis(50));
        release.send(()).unwrap();
        assert!(!was_cancelled.recv_timeout(Duration::from_secs(10)).unwrap());
    });
}

#[test]
fn repeated_losses_are_rescanned_with_growing_delays() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, true);
    let started = Instant::now();
    s.lock().lost = true;
    wait("first loss: at once", || scans(&s) == 2 && ready(&e, slot));
    assert!(started.elapsed() < Duration::from_millis(250));
    let again = Instant::now();
    s.lock().lost = true;
    wait("taken", || !s.lock().lost);
    s.lock().log.push(Change::Upsert(entry(12, 10, "beta.txt", false)));
    wait("changes still arrive", || hits(&e, "beta").len() == 1);
    wait("held back", || scans(&s) == 3 && ready(&e, slot));
    assert!(again.elapsed() >= Duration::from_millis(300), "{:?}", again.elapsed());
    let third = Instant::now();
    s.lock().lost = true;
    wait("longer", || scans(&s) == 4);
    assert!(third.elapsed() >= Duration::from_millis(600), "{:?}", third.elapsed());
}

#[test]
fn a_failure_is_cleared_by_an_empty_poll() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, true);
    e.scan_with(slot, Box::new(|_, _, _| Err(io::Error::from(io::ErrorKind::PermissionDenied))));
    wait("failed", || matches!(status(&e), VolumeState::Failed(_)));
    s.lock().nothing = true;
    wait("ready again", || status(&e) == VolumeState::Ready);
    assert_eq!(scans(&s), 1);
}

#[test]
fn an_abbreviation_and_a_parent_match_report_a_record_once() {
    let dir = TempDir::new();
    let mut st = build(
        &dir,
        1,
        collect([entry(10, ROOT, "abc", true), entry(11, 10, "a_b_c report", false)]),
        &Rules::default(),
    );
    let fuzzy = SearchOptions { fuzzy: true, ..all() };
    let once = (vec![r"\abc\a_b_c report".to_string()], 1);
    assert_eq!(find(&st, "abc report", vec![0], &fuzzy), once);
    // The same for a changed record, which is searched on its own.
    st.apply(Change::Upsert(entry(11, 10, "a_b_c report 2", false)), &mut Vec::new());
    assert_eq!(find(&st, "abc report", vec![0], &fuzzy).1, 1);
}

#[test]
fn new_folders_know_whether_they_have_content() {
    let dir = TempDir::new();
    let mut st = build(&dir, 1, collect([entry(10, ROOT, "docs", true)]), &Rules::default());
    let mut new = Vec::new();
    st.apply(Change::Upsert(entry(20, 10, "unzipped", true)), &mut new);
    let v = st.base.clone();
    assert!(!st.has_children(&v.view(), new[0]));
    st.apply(Change::Upsert(entry(21, 20, "f", false)), &mut new);
    assert!(st.has_children(&v.view(), new[0]));
    st.apply(Change::Delete(21), &mut new);
    assert!(!st.has_children(&v.view(), new[0]));
}

#[test]
fn a_closed_folder_loses_its_content_and_gets_it_back() {
    let dir = TempDir::new();
    let s = script([
        entry(10, ROOT, "reopened", true),
        entry(11, 10, "secret.txt", false),
        entry(12, 10, "sub", true),
        entry(13, 12, "deeper.txt", false),
    ]);
    let e = engine(&dir);
    let slot = add(&e, "E:", 1, &s, true);
    wait("ready", || ready(&e, slot));
    s.lock().log.push(Change::Listing { id: 10, listable: false });
    wait("closed", || hits(&e, "secret").is_empty() && hits(&e, "deeper").is_empty());
    assert!(hits(&e, "sub").is_empty());
    assert_eq!(hits(&e, "reopened").len(), 1, "the folder itself stays");
    s.lock().log.push(Change::Listing { id: 10, listable: true });
    wait("listed again", || hits(&e, "came-along").len() == 1);
}

#[test]
fn snapshots_of_the_first_format_are_refused() {
    let dir = TempDir::new();
    drop(build(&dir, 1, collect([entry(10, ROOT, "a", false)]), &Rules::default()));
    let path = dir.0.join("1.idx");
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[8..16].copy_from_slice(&1u64.to_le_bytes());
    std::fs::write(&path, bytes).unwrap();
    assert!(base::Base::open(&path).is_err());
}

// ---- comparing scans ----------------------------------------------------------------------------

/// Everything that can be seen of each record, sorted.
type Record = (Vec<u8>, u64, u32, u32, u8, i8);

fn records(st: &State) -> Vec<Record> {
    let v = st.base.view();
    let record = |node| {
        let m = st.meta(&v, node);
        let path = st.rel_path(&v, node).expect("live record without a path").0;
        (path, st.id(&v, node), m.size, m.modified, m.flags, st.bias(&v, node))
    };
    let mut list: Vec<Record> = st.live_nodes().map(record).collect();
    assert_eq!(list.len(), st.live(), "live count");
    list.sort();
    list
}

/// The snapshot of `st` with its saved delta, as the next start has it.
fn reloaded(dir: &TempDir, st: &State) -> State {
    let store = Store::new(&dir.0, 1).unwrap();
    store.save_delta(1, None, st).unwrap();
    let mut again = State::new(st.info.clone(), st.base.clone(), st.rules.clone(), 2);
    assert_eq!(store.load_delta(1, &mut again), Some(None));
    again
}

/// A file name that no mapped snapshot has.
fn fresh_seq() -> u32 {
    static SEQ: AtomicU32 = AtomicU32::new(5000);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// Scans `entries` against the state and applies what differs. True when the state changed.
fn rescan(dir: &TempDir, st: State, entries: &[OwnedEntry], bound: usize) -> (State, bool) {
    let rules = st.rules.clone();
    let shared = RwLock::new(Some(Arc::new(st)));
    let scanned = {
        let st = shared.read().clone().unwrap();
        let mut sink = Compare::new(&st, bound);
        entries.iter().for_each(|e| push(&mut sink, e));
        sink.finish()
    };
    match scanned {
        Scanned::Diff(diff) => {
            let changed = diff.apply(&shared);
            let st = shared.into_inner().unwrap();
            (Arc::into_inner(st).unwrap(), changed)
        }
        Scanned::Full(all) => (build(dir, fresh_seq(), all, &rules), true),
    }
}

/// A drive as a scan reports it: several names per file, orphans, closed and excluded folders.
#[derive(Clone)]
struct Drive {
    entries: Vec<OwnedEntry>,
    next_id: u64,
}

const NAMES: [&str; 12] =
    ["a", "b", "Docs", "keep", "secret", "node_modules", "temp", "Übung", "x.txt", "y.exe", "report", "日本"];

impl Drive {
    fn dirs(&self) -> Vec<u64> {
        let dirs = self.entries.iter().filter(|e| e.flags & flags::DIR != 0).map(|e| e.id);
        dirs.chain([ROOT]).collect()
    }

    /// Is folder `id` equal to `of` or below it?
    fn inside(&self, mut id: u64, of: u64) -> bool {
        while id != ROOT {
            if id == of {
                return true;
            }
            let Some(e) = self.entries.iter().find(|e| e.id == id) else { return false };
            id = e.parent;
        }
        false
    }

    /// Is there such a name in the folder, in whatever case?
    fn taken(&self, parent: u64, name: &[u16]) -> bool {
        let fold = |n: &[u16]| String::from_utf16_lossy(n).to_lowercase();
        self.entries.iter().any(|e| e.parent == parent && fold(&e.name) == fold(name))
    }

    fn free_name(&self, r: &mut Rng, parent: u64) -> Vec<u16> {
        loop {
            let mut name = NAMES[r.below(NAMES.len())].to_string();
            if r.chance(70) {
                name = format!("{name}{}", r.below(30));
            }
            let name: Vec<u16> = name.encode_utf16().collect();
            if !self.taken(parent, &name) {
                return name;
            }
        }
    }

    fn add(&mut self, r: &mut Rng, parent: u64, dir: bool) {
        let name = self.free_name(r, parent);
        let size = (!dir).then(|| r.below(5000) as u64);
        let flags = if dir { flags::DIR } else { 0 };
        let modified = Some(1_000_000 + r.below(100) as i64);
        self.entries.push(OwnedEntry { id: self.next_id, parent, name, size, modified, flags });
        self.next_id += 1;
    }

    fn mutate(&mut self, r: &mut Rng) {
        let dirs = self.dirs();
        let into = dirs[r.below(dirs.len())];
        if self.entries.is_empty() || r.chance(25) {
            let dir = r.chance(35);
            return self.add(r, into, dir);
        }
        let at = r.below(self.entries.len());
        let old = self.entries[at].clone();
        let is_dir = old.flags & flags::DIR != 0;
        match r.below(10) {
            // Delete a file or folder, with all names and all that is in it.
            0 => {
                let mut gone = vec![old.id];
                while let Some(id) = gone.pop() {
                    let children =
                        self.entries.iter().filter(|e| e.parent == id && e.flags & flags::DIR != 0);
                    gone.extend(children.map(|e| e.id));
                    self.entries.retain(|e| e.id != id && e.parent != id);
                }
            }
            // Delete one name; of a folder that leaves orphans.
            1 => drop(self.entries.remove(at)),
            2 => self.entries[at].name = self.free_name(r, old.parent),
            // Only the case of the name.
            3 => {
                let name = String::from_utf16_lossy(&old.name);
                let other =
                    if name == name.to_uppercase() { name.to_lowercase() } else { name.to_uppercase() };
                self.entries[at].name = other.encode_utf16().collect();
            }
            4 if !self.inside(into, old.id) => {
                let name = if r.chance(50) { self.free_name(r, into) } else { old.name.clone() };
                if !self.taken(into, &name) {
                    (self.entries[at].parent, self.entries[at].name) = (into, name);
                }
            }
            // Another name of the same file.
            5 if !is_dir => {
                let name = self.free_name(r, into);
                self.entries.push(OwnedEntry { parent: into, name, ..old });
            }
            6 => {
                let (size, modified) = (r.below(5000) as u64, 1_000_000 + r.below(100) as i64);
                for e in self.entries.iter_mut().filter(|e| e.id == old.id) {
                    (e.size, e.modified) = ((!is_dir).then_some(size), Some(modified));
                }
            }
            7 if is_dir => self.entries[at].flags ^= flags::UNLISTED,
            // A file or folder replaced by the other kind under the same name; a path hash keeps
            // its id then, other file systems give a new one.
            8 if self.entries.iter().filter(|e| e.id == old.id).count() == 1 => {
                if r.chance(50) {
                    self.entries[at].id = self.next_id;
                    self.next_id += 1;
                }
                self.entries[at].flags = if is_dir { 0 } else { flags::DIR };
                self.entries[at].size = is_dir.then_some(7);
            }
            _ => self.entries[at].flags ^= flags::HIDDEN,
        }
    }

    /// The entries of a walk that saw some folder in two places.
    fn listed_twice(&self, r: &mut Rng) -> Vec<OwnedEntry> {
        let mut list = self.entries.clone();
        let folders: Vec<&OwnedEntry> = self.entries.iter().filter(|e| e.flags & flags::DIR != 0).collect();
        if folders.is_empty() {
            return list;
        }
        for _ in 0..1 + r.below(3) {
            let folder = folders[r.below(folders.len())];
            let dirs = self.dirs();
            let into = dirs[r.below(dirs.len())];
            if self.inside(into, folder.id) {
                continue;
            }
            let name = self.free_name(r, into);
            let copy = OwnedEntry { parent: into, name, ..folder.clone() };
            // Before or after the entry that stays.
            list.insert(r.below(list.len() + 1), copy);
            if r.chance(50) {
                list.extend(self.entries.iter().filter(|e| e.parent == folder.id).cloned());
            }
        }
        list
    }

    /// In any order, or folder by folder as a walk delivers it.
    fn scanned(&self, r: &mut Rng) -> Vec<OwnedEntry> {
        let mut list = self.entries.clone();
        for i in (1..list.len()).rev() {
            list.swap(i, r.below(i + 1));
        }
        if r.chance(60) {
            list.sort_by(|a, b| (a.parent, &a.name).cmp(&(b.parent, &b.name)));
        }
        list
    }
}

/// Searches, folder listings and path lookups give the same on both.
fn assert_same(got: &State, want: &State, what: &str) {
    assert_eq!(records(got), records(want), "{what}");
    for text in ["report", "a", "ext:txt", "keep\\a", "size:<=2000b", "folder: -temp"] {
        let sorted = |st: &State| {
            let mut found = find(st, text, vec![0], &all()).0;
            found.sort();
            found
        };
        assert_eq!(sorted(got), sorted(want), "{what}: search {text:?}");
    }
    let (g, w) = (got.base.view(), want.base.view());
    let listing = |st: &State, v: &base::View, comps: &[Vec<u8>]| {
        let dir = st.lookup(v, comps)?;
        let mut names: Vec<Vec<u8>> = st.children(v, dir).iter().map(|&c| st.name(v, c).to_vec()).collect();
        names.sort();
        Some(names)
    };
    for record in records(want) {
        let path = format!("E:{}", String::from_utf8(record.0).unwrap());
        let comps = crate::rules::components_below("E:", &path).unwrap();
        assert_eq!(listing(got, &g, &comps), listing(want, &w, &comps), "{what}: list {path}");
    }
}

#[test]
fn comparing_scans_match_a_full_build() {
    let dir = TempDir::new();
    let exclusions = Exclusions { paths: vec![r"E:\keep\secret".into()], names: vec!["node_modules".into()] };
    let ruled = Rules::new("E:", &exclusions, &[r"E:\docs".into()], &[r"E:\keep".into()]);
    for seed in 1..=150u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let rules = if seed % 2 == 0 { ruled.clone() } else { Rules::default() };
        let mut drive = Drive { entries: Vec::new(), next_id: 100 };
        for _ in 0..r.below(120) {
            drive.mutate(&mut r);
        }
        let mut st = build(&dir, fresh_seq(), collect(drive.scanned(&mut r)), &rules);
        for round in 0..5 {
            for _ in 0..r.below(if round % 2 == 0 { 8 } else { 60 }) {
                drive.mutate(&mut r);
            }
            // Live changes in between, some of which the drive does not bear out: moves that leave
            // stale ranks behind, records that are there no longer, new slots to compare with.
            let live = r.chance(50);
            if live {
                let mut other = drive.clone();
                for _ in 0..r.below(20) {
                    other.mutate(&mut r);
                }
                for e in other.entries.iter().filter(|e| !drive.entries.contains(e)) {
                    st.apply(Change::Upsert(e.clone()), &mut Vec::new());
                }
                for e in drive.entries.iter().filter(|e| !other.entries.iter().any(|o| o.id == e.id)) {
                    st.apply(Change::Delete(e.id), &mut Vec::new());
                }
            }
            // A walk during which a folder was moved lists it twice, sometimes its content too.
            // The next clean scan has to put that right.
            if r.chance(30) {
                let list = drive.listed_twice(&mut r);
                if r.chance(50) {
                    st = build(&dir, fresh_seq(), collect(list), &rules);
                } else {
                    st = rescan(&dir, st, &list, usize::MAX).0;
                }
            }
            // Now and then the comparison is given up half way.
            let bound = if r.chance(10) { r.below(10) } else { usize::MAX };
            let list = drive.scanned(&mut r);
            let want = build(&dir, fresh_seq(), collect(list.clone()), &rules);
            let before = (!live).then(|| records(&st));
            let (next, changed) = rescan(&dir, st, &list, bound);
            st = next;
            let what = format!("seed {seed} round {round} bound {bound}");
            assert_same(&st, &want, &what);
            assert!(changed || before.is_none_or(|b| b == records(&st)), "{what}: an unreported change");
            if bound == usize::MAX {
                let again = reloaded(&dir, &st);
                assert_same(&again, &want, &format!("{what} reloaded"));
                // The same entries once more, on what a restart would have: nothing to do.
                let (same, changed) = rescan(&dir, again, &drive.scanned(&mut r), usize::MAX);
                assert!(!changed, "{what}: changed by the same entries");
                assert_same(&same, &want, &format!("{what} twice"));
            }
            drop(want);
            // And now and then a compaction.
            if r.chance(15) {
                let mut c = Collector::default();
                st.export(&mut c);
                st = build(&dir, fresh_seq(), c, &rules);
            }
        }
    }
}

#[test]
fn a_saved_delta_is_refused_when_damaged_or_of_another_snapshot() {
    let dir = TempDir::new();
    let rules = Rules::default();
    let list = [entry(10, ROOT, "docs", true), entry(11, 10, "a.txt", false), entry(12, 10, "b.txt", false)];
    let st = build(&dir, 1, collect(list.clone()), &rules);
    let new = [entry(10, ROOT, "papers", true), entry(11, 10, "a.txt", false), entry(13, 10, "c", true)];
    let (st, changed) = rescan(&dir, st, &new, usize::MAX);
    assert!(changed);
    let store = Store::new(&dir.0, 1).unwrap();
    let cursor = Some(Cursor { journal_id: 9, next: -2 });
    store.save_delta(7, cursor, &st).unwrap();
    let fresh = || State::new(st.info.clone(), st.base.clone(), rules.clone(), 2);
    let mut again = fresh();
    assert_eq!(store.load_delta(7, &mut again), Some(cursor));
    assert_eq!(records(&again), records(&st));

    let path = dir.0.join(format!("{:016x}-{:08}.delta", 1, 7));
    let good = std::fs::read(&path).unwrap();
    for i in 0..good.len() {
        let mut bad = good.clone();
        bad[i] ^= 0x40;
        std::fs::write(&path, &bad).unwrap();
        let mut untouched = fresh();
        assert_eq!(store.load_delta(7, &mut untouched), None, "flip at {i}");
        std::fs::write(&path, &good[..i]).unwrap();
        assert_eq!(store.load_delta(7, &mut untouched), None, "cut at {i}");
        assert_eq!(untouched.delta_size(), 0);
    }
    std::fs::write(&path, &good).unwrap();
    let other = build(&dir, 2, collect([entry(10, ROOT, "other", true)]), &rules);
    let mut other = State::new(other.info.clone(), other.base.clone(), rules.clone(), 3);
    assert_eq!(store.load_delta(7, &mut other), None);
}

fn snapshots(dir: &TempDir) -> Vec<String> {
    let names = std::fs::read_dir(&dir.0).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap());
    let mut list: Vec<String> = names.filter(|n| n.ends_with(".idx")).collect();
    list.sort();
    list
}

fn checking(e: &Engine) -> bool {
    e.status()[0].checking
}

#[test]
fn a_drive_without_a_journal_is_compared_and_keeps_its_snapshot() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, false);
    let first = snapshots(&dir);
    // Nothing differs: nothing is written.
    e.shutdown();
    drop(e);
    s.lock().hold = true;
    let e = engine(&dir);
    add(&e, "E:", 1, &s, false);
    wait("checking", || scans(&s) == 2 && checking(&e));
    assert_eq!((status(&e), e.status()[0].records), (VolumeState::Scanning, 2));
    assert_eq!(hits(&e, "alpha").len(), 1, "searchable while it is checked");
    s.lock().hold = false;
    wait("checked", || ready(&e, slot) && !checking(&e));
    e.shutdown();
    drop(e);
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1, "only the snapshot");
    assert_eq!(snapshots(&dir), first);
    assert_eq!(s.lock().quiet, [false, true]);

    // Something differs: it is kept beside the snapshot and shown at once by the next start.
    s.lock().entries.push(entry(12, ROOT, "beta.txt", false));
    let e = engine(&dir);
    add(&e, "E:", 1, &s, false);
    wait("found", || hits(&e, "beta").len() == 1);
    e.shutdown();
    drop(e);
    s.lock().hold = true;
    let e = engine(&dir);
    add(&e, "E:", 1, &s, false);
    wait("checking", || scans(&s) == 4);
    assert_eq!((hits(&e, "beta").len(), hits(&e, "alpha").len()), (1, 1), "from the delta file");
    s.lock().hold = false;
    wait("checked", || ready(&e, slot) && !checking(&e));
    assert_eq!(snapshots(&dir), first);

    // A rebuild that was asked for does not compare.
    s.lock().hold = true;
    e.rebuild(slot);
    wait("rebuilding", || scans(&s) == 5 && status(&e) == VolumeState::Scanning);
    assert!(!checking(&e));
    s.lock().hold = false;
    wait("rebuilt", || ready(&e, slot));
    assert_ne!(snapshots(&dir), first);
    assert_eq!(s.lock().quiet.last(), Some(&false));
}

#[test]
fn changes_of_a_watched_drive_are_saved_without_a_journal() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, false);
    s.lock().log.push(Change::Upsert(entry(12, 10, "watched.txt", false)));
    wait("live update", || hits(&e, "watched").len() == 1);
    e.pause(slot);
    wait("paused", || status(&e) == VolumeState::Paused);
    e.shutdown();
    drop(e);
    s.lock().log.clear();
    s.lock().hold = true;
    let e = engine(&dir);
    add(&e, "E:", 1, &s, false);
    wait("checking", || scans(&s) == 2);
    assert_eq!(hits(&e, "watched").len(), 1, "the last known state");
    s.lock().hold = false;
    wait("the drive does not have it", || hits(&e, "watched").is_empty());
}

#[test]
fn an_incomplete_comparing_scan_changes_nothing() {
    let dir = TempDir::new();
    let (e, _, s) = one_volume(&dir, true);
    let first = snapshots(&dir);
    s.lock().entries = vec![entry(30, ROOT, "gamma.txt", false), entry(31, ROOT, "delta.txt", false)];
    s.lock().partial = Some(1);
    s.lock().lost = true;
    wait("scanned", || scans(&s) == 2);
    wait("ready until the next try", || status(&e) == VolumeState::Ready && !checking(&e));
    e.shutdown();
    assert_eq!((hits(&e, "alpha").len(), hits(&e, "gamma").len()), (1, 0));
    assert_eq!(snapshots(&dir), first);
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn too_many_differences_become_a_full_build_from_one_walk() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, true);
    let first = snapshots(&dir);
    s.lock().entries.extend((0..700).map(|i| entry(100 + i, 10, &format!("new-{i}.txt"), false)));
    s.lock().lost = true;
    wait("rebuilt", || scans(&s) == 2 && ready(&e, slot) && hits(&e, "new-699").len() == 1);
    assert_eq!(e.status()[0].records, 702);
    assert_eq!(hits(&e, "alpha"), [r"E:\docs\alpha.txt"], "what was compared is kept");
    assert_ne!(snapshots(&dir), first);
}

#[test]
fn a_new_journal_is_compared_once_and_accepted_afterwards() {
    let dir = TempDir::new();
    let (e, slot, s) = one_volume(&dir, true);
    let first = snapshots(&dir);
    e.shutdown();
    drop(e);
    s.lock().recreated = 1;
    s.lock().entries.push(entry(12, 10, "beta.txt", false));
    let e = engine(&dir);
    add(&e, "E:", 1, &s, true);
    wait("compared", || hits(&e, "beta").len() == 1 && ready(&e, slot));
    e.shutdown();
    drop(e);
    let e = engine(&dir);
    add(&e, "E:", 1, &s, true);
    wait("ready", || ready(&e, slot) && hits(&e, "beta").len() == 1);
    s.lock().log.push(Change::Upsert(entry(13, 10, "live.txt", false)));
    wait("journal goes on", || hits(&e, "live").len() == 1);
    assert_eq!(scans(&s), 2, "no scan at the third start");
    assert_eq!(snapshots(&dir), first);
}

#[test]
fn a_drive_that_fills_several_chunks_is_built_right() {
    let dir = TempDir::new();
    // Enough for more than one chunk of every column and of the names, and for several pieces of
    // the writer. Folders of 7, each file listed before its folder now and then.
    let count = 300_000u64;
    let folder = |i: u64| 100 + i / 8 * 8;
    let made = |i: u64| {
        let parent = if i.is_multiple_of(8) { ROOT } else { folder(i) };
        let mut e = entry(100 + i, parent, &format!("entry number {i:07}.e{}", i % 50), i.is_multiple_of(8));
        e.size = (!i.is_multiple_of(8)).then_some(i);
        e
    };
    let order = (0..count).map(|i| if i % 16 < 8 { i ^ 7 } else { i });
    let st = build(&dir, 1, collect(order.map(made)), &Rules::default());
    assert_eq!(st.live() as u64, count);
    let v = st.base.view();
    assert_eq!(v.name_off.len(), st.base.len() + 1);
    for node in st.live_nodes() {
        let i = st.id(&v, node) - 100;
        let want = made(i);
        let name = String::from_utf16(&want.name).unwrap();
        assert_eq!(st.name(&v, node), name.as_bytes());
        assert_eq!(st.folded(&v, node), name.as_bytes());
        assert_eq!(st.id(&v, st.parent(&v, node)), want.parent);
        assert_eq!(st.meta(&v, node).size, base::pack_size(want.size));
        assert_eq!(st.node_by_id(&v, want.id), Some(node));
    }
    assert_eq!(
        find(&st, "ext:e7", vec![0], &all()).1 as u64,
        (0..count).filter(|i| i % 50 == 7 && !i.is_multiple_of(8)).count() as u64
    );
    // The same entries again: nothing differs.
    let (_, changed) = rescan(&dir, st, &(0..count).map(made).collect::<Vec<_>>(), usize::MAX);
    assert!(!changed);
}

/// `a`, `b` and, in `a`, the folder `moved` with a file and a folder in it.
fn to_be_moved() -> [OwnedEntry; 6] {
    [
        entry(10, ROOT, "a", true),
        entry(11, ROOT, "b", true),
        entry(20, 10, "moved", true),
        entry(30, 20, "x.txt", false),
        entry(31, 20, "sub", true),
        entry(32, 31, "y.txt", false),
    ]
}

/// The same after the move to `b`, and as a walk saw it that ran meanwhile.
fn moved_and_listed_twice() -> (Vec<OwnedEntry>, Vec<OwnedEntry>) {
    let mut after = to_be_moved().to_vec();
    after[2].parent = 11;
    let mut twice = to_be_moved().to_vec();
    twice.push(after[2].clone());
    (after, twice)
}

#[test]
fn a_folder_listed_twice_by_a_full_build_loses_nothing_later() {
    let dir = TempDir::new();
    let (after, twice) = moved_and_listed_twice();
    let st = build(&dir, fresh_seq(), collect(twice.clone()), &Rules::default());
    let want = build(&dir, fresh_seq(), collect(after.clone()), &Rules::default());
    // While it is listed twice, a second look finds nothing new.
    let (st, _) = rescan(&dir, st, &twice, usize::MAX);
    let (st, changed) = rescan(&dir, st, &twice, usize::MAX);
    assert!(!changed, "the same double listing must not count as a change");
    let (st, _) = rescan(&dir, st, &after, usize::MAX);
    assert_same(&st, &want, "after the move");
    assert!(!rescan(&dir, st, &after, usize::MAX).1);
}

#[test]
fn a_folder_listed_twice_by_a_comparing_scan_loses_nothing_later() {
    let dir = TempDir::new();
    let (after, twice) = moved_and_listed_twice();
    let st = build(&dir, fresh_seq(), collect(to_be_moved()), &Rules::default());
    let want = build(&dir, fresh_seq(), collect(after.clone()), &Rules::default());
    let (st, _) = rescan(&dir, st, &twice, usize::MAX);
    let (st, _) = rescan(&dir, st, &after, usize::MAX);
    assert_same(&st, &want, "after the move");
}

#[test]
fn a_delta_with_deaths_that_can_not_be_is_refused() {
    let dir = TempDir::new();
    let st = build(&dir, fresh_seq(), collect([entry(10, ROOT, "a", false)]), &Rules::default());
    let store = Store::new(&dir.0, 1).unwrap();
    store.save_delta(1, None, &st).unwrap();
    let path = dir.0.join(format!("{:016x}-{:08}.delta", 1, 1));
    let good = std::fs::read(&path).unwrap();
    // Before the dead words: magic, identity, has cursor, journal, position.
    let at = 8 + 8 + 1 + 8 + 8;
    let load = |word: u64| {
        let mut b = good[..at].to_vec();
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&word.to_le_bytes());
        b.extend_from_slice(&good[at + 4..good.len() - 8]);
        let sum = base::checksum(1, &b);
        b.extend_from_slice(&sum.to_le_bytes());
        std::fs::write(&path, b).unwrap();
        let mut again = State::new(st.info.clone(), st.base.clone(), st.rules.clone(), 2);
        store.load_delta(1, &mut again).map(|_| again.live())
    };
    assert_eq!(load(0b10), Some(0), "the one record can be dead");
    for word in [0b01, 0b100, 1 << 63, u64::MAX] {
        assert_eq!(load(word), None, "{word:#x}");
    }
}

#[test]
fn an_incomplete_first_scan_leaves_the_volume_offline() {
    let dir = TempDir::new();
    let s = script([entry(11, ROOT, "alpha.txt", false)]);
    s.lock().partial = Some(0);
    let e = engine(&dir);
    add(&e, "E:", 1, &s, true);
    wait("offline until the next try", || status(&e) == VolumeState::Offline);
    assert!(!checking(&e));
}

#[cfg(windows)]
#[test]
fn a_snapshot_that_can_not_be_read_is_kept() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TempDir::new();
    let store = Store::new(&dir.0, 1).unwrap();
    let path = store.snapshot_path(1);
    let meta = Meta { key: 1, root_id: ROOT, cursor: None, built: 0, rules: 0 };
    drop(collect([entry(10, ROOT, "a", false)]).write(&path, &meta, &Rules::default(), true).unwrap());
    let held = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
    let (found, next) = store.load();
    assert!(found.is_none() && next == 2);
    drop(held);
    assert!(store.load().0.is_some(), "it is still there");
    // Wrong content is another matter.
    std::fs::write(&path, b"not an index").unwrap();
    assert!(store.load().0.is_none());
    assert!(!path.exists());
}

#[test]
fn a_large_delta_is_compacted() {
    let dir = TempDir::new();
    let (e, _, s) = one_volume(&dir, true);
    let first = snapshots(&dir);
    let new = |i: u64| Change::Upsert(entry(100 + i, 10, &format!("new-{i}.txt"), false));
    s.lock().log.extend((0..400).map(new));
    wait("applied", || hits(&e, "new-399").len() == 1);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(snapshots(&dir), first, "below the limit");
    s.lock().log.extend((400..600).map(new));
    wait("compacted", || snapshots(&dir) != first && e.status()[0].records == 602);
    assert_eq!(e.status()[0].records, 602);
    assert_eq!(hits(&e, "new-599").len(), 1);
}

#[test]
fn a_pile_of_changes_is_saved_without_a_journal() {
    let dir = TempDir::new();
    let (e, _, s) = one_volume(&dir, false);
    let deltas = || {
        let names = std::fs::read_dir(&dir.0).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap());
        names.filter(|n| n.ends_with(".delta")).count()
    };
    let new = |i: u64| Change::Upsert(entry(100 + i, 10, &format!("new-{i}.txt"), false));
    s.lock().log.extend((0..60).map(new));
    wait("applied", || hits(&e, "new-59").len() == 1);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(deltas(), 0, "a few changes wait for the shutdown");
    s.lock().log.extend((60..200).map(new));
    wait("saved while running", || deltas() == 1);
}

/// `cargo test --release -p index-engine bench_latin -- --ignored --nocapture`
#[test]
#[ignore = "micro benchmark: read the printed times"]
fn bench_latin_names() {
    const WORDS: [&str; 12] = [
        "report", "invoice", "photo", "setup", "readme", "backup", "project", "music", "notes", "draft",
        "budget", "config",
    ];
    let dir = TempDir::new();
    let mut r = Rng(0x2545_F491_4F6C_DD1D);
    let mut list: Vec<_> = (0..1_000).map(|i| entry(10 + i, ROOT, &format!("folder{i}"), true)).collect();
    for i in 0..1_000_000u64 {
        let (a, b) = (WORDS[r.below(WORDS.len())], WORDS[r.below(WORDS.len())]);
        list.push(entry(2_000 + i, 10 + i % 1_000, &format!("{a}_{b} {}.dat", r.below(10_000)), false));
    }
    let st = build(&dir, 1, collect(list), &Rules::default());
    for text in ["b", "bj", "report", "beijing", "zqxv", "photo draft"] {
        let q = query(text);
        let mut times = Vec::new();
        let mut total = 0;
        for _ in 0..31 {
            let start = Instant::now();
            let target = [Target { slot: 0, state: &st, dirs: vec![0] }];
            total = run(&target, &q, &SearchOptions::default(), &CancelToken::never()).total;
            times.push(start.elapsed());
        }
        times.sort();
        println!("{text:12} median {:?} min {:?}, {total} results", times[15], times[0]);
    }
}

#[test]
fn pinyin_finds_chinese_names() {
    let dir = TempDir::new();
    let list = vec![
        entry(10, ROOT, "北京", true),
        entry(11, 10, "report.txt", false),
        entry(12, ROOT, "银行账单.pdf", false),
        entry(13, ROOT, "my 上海report", false),
        entry(14, ROOT, "bj.txt", false),
        entry(15, ROOT, "Ünïcode job", false),
    ];
    let st = build(&dir, 1, collect(list), &Rules::default());
    let names = |text: &str| {
        let (mut found, total) = find(&st, text, vec![0], &SearchOptions::default());
        assert_eq!(found.len(), total, "{text}: reported twice");
        found.sort();
        found
    };
    assert_eq!(find(&st, "bj", vec![0], &all()).0, ["\\bj.txt", "\\北京"]);
    assert_eq!(names("beij"), ["\\北京"]);
    assert_eq!(names("yhzd"), ["\\银行账单.pdf"]);
    assert_eq!(names("yhzd ext:pdf"), ["\\银行账单.pdf"]);
    assert_eq!(names("shrep"), ["\\my 上海report"]);
    assert_eq!(names("sh report"), ["\\my 上海report"]);
    assert_eq!(names("bj report"), ["\\北京\\report.txt"], "the folder matches by Pinyin");
    assert_eq!(names("zd 银行"), ["\\银行账单.pdf"]);
    assert_eq!(names("report -bj"), ["\\my 上海report", "\\北京\\report.txt"], "exclusion is literal");
    assert!(names("\"bj\"") == ["\\bj.txt"] && names("zzz").is_empty());

    let only = SearchOptions { only: Some(vec![StableId { volume: 1, file: 10 }]), ..Default::default() };
    assert_eq!(find(&st, "bj", vec![0], &only).1, 1);
}

#[test]
fn pinyin_looks_only_at_blocks_with_chinese_names() {
    let dir = TempDir::new();
    let count = u64::from(base::HAN_BLOCK) * 3;
    let mut list: Vec<_> = (0..count).map(|i| entry(10 + i, ROOT, &format!("a{i} é"), false)).collect();
    list.push(entry(10 + count, ROOT, "北京", false));
    let st = build(&dir, 1, collect(list), &Rules::default());
    let blocks = st.base.han_blocks();
    assert_eq!(blocks.iter().filter(|&&b| b).count(), 1, "{blocks:?}");
    assert_eq!(find(&st, "bj", vec![0], &all()).0, ["\\北京"]);
    assert_eq!(find(&st, "bj a1", vec![0], &all()).1, 0);
}

/// Two searches that meet at a new snapshot: a thread of the pool that waits for the parts of its own
/// parallel loop may start the other search in the meantime, so nothing may be locked during the loop.
#[test]
fn searches_that_meet_at_a_new_snapshot_do_not_hang() {
    let dir = TempDir::new();
    let count = u64::from(base::HAN_BLOCK) * 40;
    let list = (0..count).map(|i| entry(10 + i, ROOT, &format!("a{i} é"), false));
    drop(build(&dir, 1, collect(list), &Rules::default()));
    let path = dir.0.join("1.idx");
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let mut r = Rng(7);
        for _ in 0..200 {
            let base = base::Base::open(&path).unwrap();
            std::thread::scope(|s| {
                for late in 0..4 {
                    let wait = Duration::from_micros(late * r.below(1500) as u64);
                    let (pool, base) = (&pool, &base);
                    s.spawn(move || {
                        std::thread::sleep(wait);
                        assert_eq!(pool.install(|| base.han_blocks().len()), 41);
                    });
                }
            });
        }
        let _ = done.send(());
    });
    finished.recv_timeout(Duration::from_secs(120)).expect("the searches wait for each other");
}
