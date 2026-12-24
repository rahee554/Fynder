//! The engine against a naive reference model, plus end-to-end runs with a scripted provider.
use crate::base::{self, Meta};
use crate::builder::Collector;
use crate::engine::{Engine, ScopeStatus, VolumeState};
use crate::provider::*;
use crate::rules::Rules;
use crate::search::{run, SearchOptions, SortKey, Target};
use crate::state::State;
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
    let columns = c.finish(ROOT, rules, true);
    let meta = Meta { key: 1, root_id: ROOT, cursor: None, built: 0, rules: rules.hash };
    let b = base::write(&dir.0.join(format!("{seq}.idx")), &meta, &columns).unwrap();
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
            let mut again = State::new(st.info.clone(), st.base.clone(), rules.clone(), 2);
            for c in st.delta_changes() {
                again.apply(c, &mut Vec::new());
            }
            assert_eq!(state_paths(&again), m.paths(), "delta replay, seed {seed}");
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
    /// A scan waits while this is set, and is cut short if its token is cancelled.
    hold: bool,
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
        s.entries.iter().for_each(|e| push(sink, e));
        progress(s.entries.len() as u64);
        let cursor = self.journal.then_some(Cursor { journal_id: 1, next: s.log.len() as i64 });
        Ok(ScanOutcome { cursor, complete: true, skipped: 0 })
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
            if std::mem::take(&mut s.lost) {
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
        _: &CancelToken,
    ) -> io::Result<()> {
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
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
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
