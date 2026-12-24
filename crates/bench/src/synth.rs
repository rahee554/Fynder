//! A deterministic made-up drive: source trees, package clusters, documents, photos, downloads and
//! program folders. Entries are produced one at a time while scanning; only the names of folders
//! that are still being filled are kept.
use index_engine::{Change, EntrySink, PollOutcome, Provider, RawEntry, ScanOutcome, VolumeInfo};
use search_core::{flags, CancelToken};
use std::collections::HashSet;
use std::io;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub const ROOT: u64 = 5;
/// 2018-01-01 and 2026-12-01, fixed so that the data never depends on the clock.
const OLDEST: i64 = 1_514_764_800;
const NEWEST: i64 = 1_796_083_200;
/// Every this many files one carries the rare word.
const RARE_EVERY: u64 = 2_000;

const WORDS: [&str; 32] = [
    "alpha", "atlas", "beacon", "cedar", "client", "cobalt", "core", "delta", "engine", "falcon", "garden",
    "harbor", "index", "invoice", "kernel", "lumen", "matrix", "meadow", "nova", "orbit", "parser", "pixel",
    "portal", "quartz", "river", "server", "signal", "studio", "summit", "tracker", "vector", "widget",
];
const DOC_WORDS: [&str; 16] = [
    "Report",
    "Budget",
    "Quarterly Summary",
    "Meeting Notes",
    "Invoice",
    "Proposal",
    "Contract",
    "Roadmap",
    "Plan",
    "Minutes",
    "Forecast",
    "Übersicht",
    "Résumé",
    "日本語 メモ",
    "Отчёт",
    "Presupuesto",
];

pub struct Entry<'a> {
    pub id: u64,
    pub parent: u64,
    pub name: &'a str,
    pub size: Option<u64>,
    pub modified: i64,
    pub dir: bool,
}

/// A folder being filled.
struct Folder {
    id: u64,
    used: HashSet<String>,
}

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len() as u64) as usize]
    }
}

struct Gen<'s> {
    rng: Rng,
    next_id: u64,
    left: u64,
    files: u64,
    clusters: u64,
    sink: &'s mut dyn FnMut(Entry<'_>),
}

impl Gen<'_> {
    /// Adds one entry under a name that is free in the folder. `None` once the budget is used up.
    fn add(&mut self, folder: &mut Folder, name: String, dir: bool, size: Option<u64>) -> Option<u64> {
        if self.left == 0 {
            return None;
        }
        let mut name = name;
        if !dir {
            self.files += 1;
            if self.files.is_multiple_of(RARE_EVERY) {
                name = format!("zephyr-{name}");
            }
        }
        let dot = name.rfind('.').filter(|&i| i > 0 && !dir).unwrap_or(name.len());
        let mut unique = name.clone();
        let mut n = 1;
        while !folder.used.insert(unique.to_lowercase()) {
            n += 1;
            unique = format!("{} ({n}){}", &name[..dot], &name[dot..]);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.left -= 1;
        // Squared, so that recent files are more common.
        let age = self.rng.below(1 << 20);
        let modified = NEWEST - ((age * age) >> 10) as i64 * (NEWEST - OLDEST) / (1 << 30);
        (self.sink)(Entry { id, parent: folder.id, name: &unique, size, modified, dir });
        Some(id)
    }

    fn dir(&mut self, parent: &mut Folder, name: impl Into<String>) -> Option<Folder> {
        let id = self.add(parent, name.into(), true, None)?;
        Some(Folder { id, used: HashSet::new() })
    }

    /// A file with a size spread evenly over the orders of magnitude up to `2^bits`.
    fn file(&mut self, folder: &mut Folder, name: String, bits: u64) -> Option<u64> {
        let order = self.rng.below(bits);
        let size = self.rng.below(1 << (order + 1));
        self.add(folder, name, false, Some(size))
    }

    fn serial(&mut self) -> u64 {
        self.clusters += 1;
        self.clusters
    }

    fn source(&mut self, projects: &mut Folder) -> Option<()> {
        let name = format!("{}-{}-{}", self.rng.pick(&WORDS), self.rng.pick(&WORDS), self.serial());
        let mut root = self.dir(projects, name)?;
        let ext = self.rng.pick(&["rs", "ts", "py", "go", "cs", "cpp"]);
        for f in ["README.md", "LICENSE", "Cargo.toml", "package.json", ".gitignore"] {
            self.file(&mut root, f.to_string(), 14)?;
        }
        for top in ["src", "tests", "docs"] {
            let folder = self.dir(&mut root, top)?;
            let ext = if top == "docs" { "md" } else { ext };
            self.module(folder, ext, 0)?;
        }
        Some(())
    }

    fn module(&mut self, mut folder: Folder, ext: &str, depth: u32) -> Option<()> {
        for f in ["main", "lib", "mod"] {
            if self.rng.below(4) == 0 {
                self.file(&mut folder, format!("{f}.{ext}"), 16)?;
            }
        }
        for _ in 0..3 + self.rng.below(12) {
            let (a, b) = (self.rng.pick(&WORDS), self.rng.pick(&WORDS));
            let name = match self.rng.below(3) {
                0 => format!("{a}.{ext}"),
                1 => format!("{a}_{b}.{ext}"),
                _ => format!("{a}{}{}.{ext}", b[..1].to_uppercase(), &b[1..]),
            };
            self.file(&mut folder, name, 17)?;
        }
        if depth < 5 {
            for _ in 0..self.rng.below(if depth == 0 { 4 } else { 3 }) {
                let name = self.rng.pick(&WORDS);
                let sub = self.dir(&mut folder, name)?;
                self.module(sub, ext, depth + 1)?;
            }
        }
        Some(())
    }

    fn packages(&mut self, projects: &mut Folder) -> Option<()> {
        let name = format!("web-{}-{}", self.rng.pick(&WORDS), self.serial());
        let mut app = self.dir(projects, name)?;
        self.file(&mut app, "package.json".into(), 12)?;
        let mut modules = self.dir(&mut app, "node_modules")?;
        for _ in 0..10 + self.rng.below(60) {
            self.package(&mut modules, 0)?;
        }
        Some(())
    }

    fn package(&mut self, modules: &mut Folder, depth: u32) -> Option<()> {
        let name = format!("{}-{}", self.rng.pick(&WORDS), self.rng.pick(&["utils", "js", "core", "cli"]));
        let mut package = self.dir(modules, name)?;
        for f in ["package.json", "README.md", "LICENSE", "index.js", "index.d.ts"] {
            self.file(&mut package, f.to_string(), 14)?;
        }
        for sub in ["lib", "dist"] {
            let mut folder = self.dir(&mut package, sub)?;
            for _ in 0..1 + self.rng.below(8) {
                let stem = self.rng.pick(&WORDS);
                let ext = self.rng.pick(&["js", "js.map", "d.ts", "mjs"]);
                self.file(&mut folder, format!("{stem}.{ext}"), 16)?;
            }
        }
        if depth < 2 && self.rng.below(8) == 0 {
            let mut nested = self.dir(&mut package, "node_modules")?;
            self.package(&mut nested, depth + 1)?;
        }
        Some(())
    }

    fn documents(&mut self, documents: &mut Folder) -> Option<()> {
        let name = format!("{} {}", self.rng.pick(&DOC_WORDS), self.serial());
        let mut folder = self.dir(documents, name)?;
        for _ in 0..5 + self.rng.below(60) {
            let (a, b) = (self.rng.pick(&DOC_WORDS), self.rng.pick(&WORDS));
            let ext = self.rng.pick(&["docx", "pdf", "xlsx", "pptx", "txt", "md", "csv"]);
            let n = self.rng.below(500);
            let year = 2018 + self.rng.below(9);
            let name = match self.rng.below(3) {
                0 => format!("{a} {year}.{ext}"),
                1 => format!("{b} {a} v{n}.{ext}"),
                _ => format!("{a} - {b} {n}.{ext}"),
            };
            self.file(&mut folder, name, 24)?;
        }
        Some(())
    }

    fn photos(&mut self, pictures: &mut Folder) -> Option<()> {
        let (year, month, day) = (2018 + self.rng.below(9), 1 + self.rng.below(12), 1 + self.rng.below(28));
        let place = self.rng.pick(&["Trip", "Family", "Wedding", "Фото", "旅行", "Zürich"]);
        let name = format!("{year}-{month:02}-{day:02} {place} {}", self.serial());
        let mut folder = self.dir(pictures, name)?;
        let first = self.rng.below(8_000);
        let camera = self.rng.below(4);
        for i in 0..20 + self.rng.below(200) {
            let n = first + i;
            let name = match camera {
                0 => format!("IMG_{n:04}.JPG"),
                1 => format!("DSC_{n:04}.{}", self.rng.pick(&["JPG", "NEF"])),
                2 => format!("PXL_{year}{month:02}{day:02}_{:09}.jpg", self.rng.below(240_000_000)),
                _ => format!("IMG-{year}{month:02}{day:02}-WA{n:04}.jpg"),
            };
            self.file(&mut folder, name, 24)?;
        }
        if self.rng.below(5) == 0 {
            self.file(&mut folder, format!("VID_{year}{month:02}{day:02}.mp4"), 31)?;
        }
        Some(())
    }

    fn downloads(&mut self, downloads: &mut Folder) -> Option<()> {
        let name = format!("batch {}", self.serial());
        let mut folder = self.dir(downloads, name)?;
        for _ in 0..5 + self.rng.below(40) {
            let word = self.rng.pick(&WORDS);
            let ext = self.rng.pick(&["exe", "msi", "zip", "7z", "iso", "pdf", "mp3", "mkv", "tar.gz"]);
            let (a, b) = (self.rng.below(20), self.rng.below(100));
            self.file(&mut folder, format!("{word}-setup-{a}.{b}.{ext}"), 31)?;
        }
        Some(())
    }

    fn program(&mut self, programs: &mut Folder) -> Option<()> {
        let name = format!("{} {} {}", self.rng.pick(&WORDS), self.rng.pick(&WORDS), self.serial());
        let mut folder = self.dir(programs, name)?;
        for _ in 0..20 + self.rng.below(150) {
            let (a, b) = (self.rng.pick(&WORDS), self.rng.pick(&WORDS));
            let ext = self.rng.pick(&["dll", "dll", "dll", "exe", "xml", "dat", "json", "png", "mui"]);
            let n = self.rng.below(100);
            self.file(&mut folder, format!("{a}.{b}{n}.{ext}"), 24)?;
        }
        Some(())
    }

    fn fill(&mut self) -> Option<()> {
        let mut root = Folder { id: ROOT, used: HashSet::new() };
        // `Churn` stays empty; live changes go there.
        self.dir(&mut root, "Churn")?;
        let mut projects = self.dir(&mut root, "Projects")?;
        let mut documents = self.dir(&mut root, "Documents")?;
        let mut pictures = self.dir(&mut root, "Pictures")?;
        let mut downloads = self.dir(&mut root, "Downloads")?;
        let mut programs = self.dir(&mut root, "Program Files")?;
        loop {
            match self.rng.below(100) {
                0..=24 => self.source(&mut projects)?,
                25..=39 => self.packages(&mut projects)?,
                40..=64 => self.documents(&mut documents)?,
                65..=74 => self.photos(&mut pictures)?,
                75..=84 => self.downloads(&mut downloads)?,
                _ => self.program(&mut programs)?,
            }
            if self.left == 0 {
                return Some(());
            }
        }
    }
}

/// Produces exactly `records` entries, parents before children. Ids start at `ROOT + 1`; the first
/// entry is the folder `Churn`.
pub fn generate(seed: u64, records: u64, sink: &mut dyn FnMut(Entry<'_>)) {
    let mut g = Gen { rng: Rng::new(seed), next_id: ROOT + 1, left: records, files: 0, clusters: 0, sink };
    // `None` only says that the budget ran out in the middle of a cluster.
    let _ = g.fill();
}

pub const CHURN_DIR: u64 = ROOT + 1;

/// Changes waiting for the engine's `poll`.
#[derive(Default)]
pub struct Journal {
    queue: Mutex<Vec<Change>>,
    ready: Condvar,
}

impl Journal {
    pub fn push(&self, changes: Vec<Change>) {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner).extend(changes);
        self.ready.notify_all();
    }
}

pub struct Synth {
    pub info: VolumeInfo,
    pub seed: u64,
    pub records: u64,
    pub journal: Arc<Journal>,
    /// False: a drive without a change journal, which is read again at every start.
    pub journaled: bool,
    /// Of every thousand files, this many differ from what `generate` says.
    pub changed: u64,
}

pub fn volume(root: &str, key: u64) -> VolumeInfo {
    VolumeInfo {
        key,
        root: root.into(),
        root_id: ROOT,
        label: "synthetic".into(),
        file_system: "NTFS".into(),
        removable: false,
        network: false,
    }
}

impl Provider for Synth {
    fn info(&self) -> &VolumeInfo {
        &self.info
    }

    fn scan(
        &mut self,
        sink: &mut dyn EntrySink,
        progress: &dyn Fn(u64),
        _: &CancelToken,
    ) -> io::Result<ScanOutcome> {
        let mut wide = Vec::new();
        let mut done = 0u64;
        let changed = self.changed;
        let mut push = |id: u64, e: &Entry<'_>, name: &str, modified: i64| {
            wide.clear();
            wide.extend(name.encode_utf16());
            let flags = if e.dir { flags::DIR } else { 0 };
            let (parent, size, modified) = (e.parent, e.size, Some(modified));
            sink.push(RawEntry { id, parent, name: &wide, size, modified, flags });
            done += 1;
            if done.is_multiple_of(50_000) {
                progress(done);
            }
        };
        generate(self.seed, self.records, &mut |e| {
            let roll = e.id.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
            if e.dir || roll % 1000 >= changed {
                return push(e.id, &e, e.name, e.modified);
            }
            // A quarter each: written to, renamed, deleted, and with a new neighbour.
            match roll / 1000 % 4 {
                0 => push(e.id, &e, e.name, e.modified + 1),
                1 => push(e.id, &e, &format!("~{}", e.name), e.modified),
                2 => {}
                _ => {
                    push(e.id, &e, e.name, e.modified);
                    push(e.id | 1 << 40, &e, &format!("new {}", e.name), e.modified);
                }
            }
        });
        progress(done);
        let cursor = self.journaled.then_some(index_engine::provider::Cursor { journal_id: 1, next: 0 });
        Ok(ScanOutcome { cursor, complete: true, skipped: 0 })
    }

    fn poll(
        &mut self,
        cursor: &mut index_engine::provider::Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome> {
        let until = Instant::now() + timeout;
        let mut queue = self.journal.queue.lock().unwrap_or_else(PoisonError::into_inner);
        // A push wakes the wait at once; the slice only bounds how late a cancel is seen.
        while queue.is_empty() && !cancel.is_cancelled() && Instant::now() < until {
            let slice = Duration::from_millis(250);
            queue = self.journal.ready.wait_timeout(queue, slice).unwrap_or_else(PoisonError::into_inner).0;
        }
        cursor.next += queue.len() as i64;
        out.append(&mut queue);
        Ok(PollOutcome::Ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    type Row = (u64, u64, String, Option<u64>, i64, bool);

    fn rows(seed: u64, n: u64) -> Vec<Row> {
        let mut out = Vec::new();
        generate(seed, n, &mut |e| {
            out.push((e.id, e.parent, e.name.to_string(), e.size, e.modified, e.dir));
        });
        out
    }

    #[test]
    fn same_seed_same_drive() {
        assert_eq!(rows(7, 20_000), rows(7, 20_000));
        assert_ne!(rows(7, 2_000), rows(8, 2_000));
    }

    #[test]
    fn a_valid_tree_with_unique_names() {
        let list = rows(1, 60_000);
        assert_eq!(list.len(), 60_000);
        assert_eq!((list[0].0, list[0].2.as_str()), (CHURN_DIR, "Churn"));
        // Folder id -> depth. Parents come first, so this also rules out cycles.
        let mut depth = HashMap::from([(ROOT, 0u32)]);
        let (mut ids, mut names) = (HashSet::new(), HashSet::new());
        for (id, parent, name, size, modified, dir) in &list {
            let d = *depth.get(parent).expect("parent is an earlier folder") + 1;
            assert!(ids.insert(*id), "id twice");
            assert!(names.insert((*parent, name.to_lowercase())), "{name} twice in one folder");
            assert!(!name.is_empty() && !name.contains(['\\', '/', ':']), "{name}");
            assert_eq!(size.is_none(), *dir);
            assert!((OLDEST..=NEWEST).contains(modified));
            if *dir {
                depth.insert(*id, d);
            }
        }
        assert!(depth.values().max() >= Some(&6), "mixed depth");
        for want in ["node_modules", "zephyr-", "IMG_", "Quarterly Summary", "日本"] {
            assert!(list.iter().any(|r| r.2.contains(want)), "{want}");
        }
    }
}
