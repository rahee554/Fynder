//! Temp folder tests, plus the alternatives the walk was measured against.
use std::collections::{BTreeMap, HashMap};
use std::ffi::{c_void, OsString};
use std::fs;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use index_engine::provider::{
    Change, Cursor, EntrySink, Exclusions, FileId, Interrupter, PollOutcome, Provider, RawEntry, ScanOutcome,
    VolumeInfo, SYNTHETIC_ID,
};
use search_core::cancel::CancelSource;
use search_core::{flags, CancelToken};
use windows::core::PCWSTR;
use windows::Wdk::Storage::FileSystem::{FileIdFullDirectoryInformation, NtQueryDirectoryFileEx};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FileFullDirectoryInfo, FileIdBothDirectoryInfo, FileIdExtdDirectoryInfo, FileIdType,
    GetFileInformationByHandle, GetFileInformationByHandleEx, OpenFileById, SetFileAttributesW,
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_HIDDEN, FILE_FLAGS_AND_ATTRIBUTES, FILE_ID_DESCRIPTOR,
    FILE_SHARE_MODE,
};
use windows::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
};
use windows::Win32::System::IO::{DeviceIoControl, IO_STATUS_BLOCK};

use super::disk::DISKS;
use super::nt::{self, Class};
use super::provider::{ChangeStream, Composite, WalkProvider};
use super::volumes::{folder_root, list_volumes, normalized};
use super::wake::Wake;
use super::walk::{self, Method, WalkOptions};
use super::watch::Watcher;

// ---- measured alternatives -------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Open {
    Relative,
    Path,
    ById,
}

pub fn child_path(parent: &[u16], name: &[u16]) -> Vec<u16> {
    let mut p = Vec::with_capacity(parent.len() + name.len() + 1);
    p.extend_from_slice(parent);
    p.push(u16::from(b'\\'));
    p.extend_from_slice(name);
    p
}

pub fn open_variant(
    how: Open,
    parent: Option<&OwnedHandle>,
    id: FileId,
    path: &[u16],
) -> Result<OwnedHandle, i32> {
    if how == Open::Path {
        let mut p = path.to_vec();
        p.push(0);
        return nt::open_path(&p, nt::LIST_DIRECTORY, nt::BACKUP_SEMANTICS)
            .map_err(|_| nt::STATUS_ACCESS_DENIED);
    }
    let parent = parent.ok_or(nt::STATUS_ACCESS_DENIED)?;
    let mut descriptor = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        ..Default::default()
    };
    descriptor.Anonymous.FileId = id as i64;
    // SAFETY: the descriptor is a local; the hint handle is open.
    let h = unsafe {
        OpenFileById(
            nt::handle(parent),
            &descriptor,
            nt::LIST_DIRECTORY | 0x0010_0000,
            FILE_SHARE_MODE(7),
            None,
            FILE_FLAGS_AND_ATTRIBUTES(nt::BACKUP_SEMANTICS),
        )
    }
    .map_err(|_| nt::STATUS_ACCESS_DENIED)?;
    // SAFETY: a fresh handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(h.0) })
}

pub fn fill_variant(dir: HANDLE, class: Class, data: *mut c_void, len: u32) -> Result<bool, i32> {
    if class == Class::IdFullEx {
        let mut io_status = IO_STATUS_BLOCK::default();
        // SAFETY: synchronous handle; `data` has `len` bytes.
        let status = unsafe {
            NtQueryDirectoryFileEx(
                dir,
                None,
                None,
                None,
                &mut io_status,
                data,
                len,
                FileIdFullDirectoryInformation,
                0,
                None,
            )
        };
        return nt::finish(status.0);
    }
    let info = match class {
        Class::Win32IdBoth => FileIdBothDirectoryInfo,
        Class::Win32IdExtd => FileIdExtdDirectoryInfo,
        _ => FileFullDirectoryInfo,
    };
    // SAFETY: `data` has `len` bytes.
    match unsafe { GetFileInformationByHandleEx(dir, info, data, len) } {
        Ok(()) => Ok(true),
        Err(e) if e.code().0 as u32 == 0x8007_0012 => Ok(false),
        Err(_) => Err(nt::STATUS_ACCESS_DENIED),
    }
}

/// Longest queue of pending folders seen by any walk of this process.
pub static PEAK_QUEUE: AtomicUsize = AtomicUsize::new(0);

// ---- helpers ---------------------------------------------------------------------------------

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Temp {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "fynder-fs-{}-{}-{tag}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        // Long form: notifications and volume roots must agree with what we create.
        Temp(PathBuf::from(fs::canonicalize(&dir).unwrap().to_string_lossy().trim_start_matches(r"\\?\")))
    }
    fn info(&self) -> VolumeInfo {
        folder_root(self.0.to_str().unwrap()).unwrap()
    }
    fn file(&self, rel: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"abc").unwrap();
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Debug)]
struct Got {
    id: FileId,
    parent: FileId,
    name: Vec<u16>,
    size: Option<u64>,
    modified: Option<i64>,
    flags: u8,
}

#[derive(Default)]
struct Collect(Vec<Got>, Vec<FileId>);

impl EntrySink for Collect {
    fn unread(&mut self, folder: FileId) {
        self.1.push(folder);
    }
    fn push(&mut self, e: RawEntry<'_>) {
        self.0.push(Got {
            id: e.id,
            parent: e.parent,
            name: e.name.to_vec(),
            size: e.size,
            modified: e.modified,
            flags: e.flags,
        });
    }
}

impl Collect {
    /// Relative path → entry, resolved through parent ids.
    fn paths(&self, root: FileId) -> BTreeMap<String, Got> {
        let by_id: HashMap<FileId, &Got> = self.0.iter().map(|g| (g.id, g)).collect();
        self.0
            .iter()
            .map(|g| {
                let mut parts = vec![String::from_utf16_lossy(&g.name)];
                let mut parent = g.parent;
                while parent != root {
                    let p = by_id[&parent];
                    parts.push(String::from_utf16_lossy(&p.name));
                    parent = p.parent;
                }
                parts.reverse();
                (parts.join("\\"), g.clone())
            })
            .collect()
    }
}

fn run(info: &VolumeInfo, opts: &WalkOptions, method: Method) -> (Collect, ScanOutcome) {
    let mut sink = Collect::default();
    let outcome =
        walk::run(info, opts, method, &mut sink, &|_| {}, &CancelToken::never(), &mut || {}).unwrap();
    (sink, outcome)
}

/// (is folder, size) per relative path with std only; reparse points are not entered.
fn naive(root: &Path, at: &Path, out: &mut BTreeMap<String, (bool, Option<u64>)>) {
    for entry in fs::read_dir(at).unwrap() {
        let entry = entry.unwrap();
        let meta = entry.metadata().unwrap();
        let path = entry.path();
        let rel = path.strip_prefix(root).unwrap().to_string_lossy().into_owned();
        let link = meta.file_type().is_symlink();
        let dir = meta.is_dir() || (link && fs::metadata(&path).is_ok_and(|m| m.is_dir()));
        out.insert(rel, (dir, (!dir).then_some(meta.len())));
        if meta.is_dir() && !link {
            naive(root, &path, out);
        }
    }
}

fn junction(link: &Path, target: &Path) {
    fs::create_dir(link).unwrap();
    let wide: Vec<u16> = link.as_os_str().encode_wide().chain([0]).collect();
    let dir = nt::open_path(
        &wide,
        0x4000_0000, // GENERIC_WRITE
        nt::BACKUP_SEMANTICS | nt::OPEN_REPARSE_POINT,
    )
    .unwrap();
    let print: Vec<u16> = target.as_os_str().encode_wide().collect();
    let substitute: Vec<u16> = r"\??\".encode_utf16().chain(print.clone()).collect();
    let (s, p) = (substitute.len() as u16 * 2, print.len() as u16 * 2);
    let mut words: Vec<u16> = vec![0, s, s + 2, p];
    words.extend(&substitute);
    words.push(0);
    words.extend(&print);
    words.push(0);
    let mut data = 0xA000_0003_u32.to_le_bytes().to_vec();
    data.extend((words.len() as u16 * 2).to_le_bytes());
    data.extend([0, 0]);
    data.extend(words.iter().flat_map(|w| w.to_le_bytes()));
    let mut returned = 0;
    // SAFETY: the input buffer is passed with its length; the handle is open for writing.
    unsafe {
        DeviceIoControl(
            nt::handle(&dir),
            FSCTL_SET_REPARSE_POINT,
            Some(data.as_ptr().cast()),
            data.len() as u32,
            None,
            0,
            Some(&mut returned),
            None,
        )
    }
    .unwrap();
}

fn true_id(path: &Path) -> FileId {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let h = nt::open_path(&wide, nt::READ_ATTRIBUTES, nt::BACKUP_SEMANTICS).unwrap();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: valid handle and out structure.
    unsafe { GetFileInformationByHandle(nt::handle(&h), &mut info) }.unwrap();
    u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow)
}

fn sample_tree() -> Temp {
    let t = Temp::new("tree");
    t.file(r"a\b\c\d\e\f\g\h\i\j\deep.txt");
    for i in 0..600 {
        t.file(&format!(r"wide\file-{i:04}.dat"));
    }
    for i in 0..200 {
        t.file(&format!(r"many\dir{i}\x"));
    }
    t.file("Ünïcode Файл 日本語\\ẞ.txt");
    t.file("empty.bin");
    fs::create_dir(t.0.join("empty dir")).unwrap();
    let long = format!(r"long\{}\{}\{}\end.txt", "n".repeat(120), "o".repeat(120), "p".repeat(120));
    t.file(&long);
    let odd = OsString::from_wide(&[u16::from(b'x'), 0xD800, u16::from(b'y')]);
    fs::create_dir(t.0.join(&odd)).unwrap();
    fs::write(t.0.join(&odd).join("inside"), b"1").unwrap();
    let hidden = t.0.join("hidden.txt");
    fs::write(&hidden, b"h").unwrap();
    let wide: Vec<u16> = hidden.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: NUL terminated path.
    unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_ATTRIBUTE_HIDDEN) }.unwrap();
    junction(&t.0.join(r"a\b\loop"), &t.0);
    t
}

// ---- walk ------------------------------------------------------------------------------------

#[test]
fn walk_matches_a_naive_walk() {
    let t = sample_tree();
    let info = t.info();
    let (got, outcome) = run(&info, &WalkOptions::default(), Method::default());
    assert!(outcome.complete);
    assert_eq!(outcome.skipped, 0);
    let paths = got.paths(info.root_id);
    let mut expected = BTreeMap::new();
    naive(&t.0, &t.0, &mut expected);
    assert_eq!(paths.len(), got.0.len(), "a path was reported twice");
    let actual: BTreeMap<_, _> =
        paths.iter().map(|(p, g)| (p.clone(), (g.flags & flags::DIR != 0, g.size))).collect();
    assert_eq!(actual, expected);

    let odd = got.0.iter().find(|g| g.name.contains(&0xD800)).expect("lone surrogate kept");
    assert!(got.0.iter().any(|g| g.parent == odd.id));
    assert!(paths["hidden.txt"].flags & flags::HIDDEN != 0);
    let link = &paths[r"a\b\loop"];
    assert_eq!(link.flags & (flags::DIR | flags::REPARSE), flags::DIR | flags::REPARSE);
    let deep = r"a\b\c\d\e\f\g\h\i\j\deep.txt";
    assert_eq!(paths[deep].id, true_id(&t.0.join(deep)));
    assert_eq!(info.root_id, true_id(&t.0));
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() as i64;
    assert!((paths[deep].modified.unwrap() - now).abs() < 600);
}

#[test]
fn every_variant_finds_the_same_tree() {
    let t = sample_tree();
    let info = t.info();
    let base = run(&info, &WalkOptions::default(), Method::default()).0;
    let base: Vec<_> = base.paths(info.root_id).into_keys().collect();
    for (name, method) in variants() {
        let (got, outcome) = run(&info, &WalkOptions::default(), method);
        let paths = got.paths(info.root_id);
        // Opening by path is the one that can not reach a name Win32 can not spell.
        assert_eq!(outcome.skipped, 0, "{name}");
        assert_eq!(paths.keys().cloned().collect::<Vec<_>>(), base, "{name}");
        if method.class == Class::Full {
            assert!(got.0.iter().all(|g| g.id & SYNTHETIC_ID != 0));
        }
    }
}

#[test]
fn exclusions_and_skip_leave_contents_unread() {
    let t = Temp::new("excl");
    t.file(r"keep\node_modules\dep\x.js");
    t.file(r"keep\src\main.rs");
    t.file(r"Build\out\a.o");
    t.file(r"other\Build\out\b.o");
    t.file(r"skipme\z");
    let info = t.info();
    let exclusions = Exclusions {
        paths: vec![format!(r"{}\build\", info.root.to_uppercase())],
        names: vec!["NODE_MODULES".into()],
        ..Default::default()
    };
    let skip = |name: &[u16], depth: usize| depth == 0 && name == wide("skipme");
    let opts = WalkOptions { exclusions: &exclusions, skip: Some(&skip), ..Default::default() };
    let (got, _) = run(&info, &opts, Method::default());
    let paths: Vec<_> = got.paths(info.root_id).into_keys().collect();
    assert_eq!(
        paths,
        [
            "Build",
            "keep",
            r"keep\node_modules",
            r"keep\src",
            r"keep\src\main.rs",
            "other",
            r"other\Build",
            r"other\Build\out",
            r"other\Build\out\b.o",
            "skipme",
        ]
    );
}

#[test]
fn one_subfolder_can_be_walked() {
    let t = Temp::new("sub");
    t.file(r"a\b\c\f.txt");
    t.file(r"a\b\node_modules\x");
    t.file("outside");
    let info = t.info();
    let exclusions =
        Exclusions { paths: Vec::new(), names: vec!["node_modules".into()], ..Default::default() };
    let opts = WalkOptions { exclusions: &exclusions, ..Default::default() };
    let folder = t.0.join(r"a\b");
    let id = true_id(&folder);
    for path in [folder.to_str().unwrap().to_uppercase(), format!(r"\\?\{}\", folder.display())] {
        let mut sink = Collect::default();
        let outcome =
            walk::walk_folder(&info, &wide(&path), id, &opts, &mut sink, &CancelToken::never()).unwrap();
        assert!(outcome.complete);
        let paths: Vec<_> = sink.paths(id).into_keys().collect();
        assert_eq!(paths, ["c", r"c\f.txt", "node_modules"]);
    }
    let other = walk::walk_folder(
        &info,
        &wide(r"C:\Windows"),
        id,
        &opts,
        &mut Collect::default(),
        &CancelToken::never(),
    );
    assert!(other.is_err());
}

#[test]
fn closed_folders_are_not_read() {
    let t = Temp::new("closed");
    for file in [
        r"web\node_modules\dep\index.js",
        r"web\.git\HEAD",
        r"rust\Cargo.toml",
        r"rust\target\debug\x.exe",
        r"rust\src\main.rs",
        r"plain\target\notes.txt",
        r"env\pyvenv.cfg",
        r"env\Lib\m.py",
        r"js\package.json",
        r"js\dist\a.js",
        r"views\0123456789abcdef0123456789abcdef.php",
        r"views\sub\b.php",
    ] {
        t.file(file);
    }
    let info = t.info();
    let listed = |opts: &WalkOptions| -> Vec<String> {
        run(&info, opts, Method::default()).0.paths(info.root_id).into_keys().collect()
    };
    assert_eq!(
        listed(&WalkOptions::default()),
        [
            "env",
            // Seen while the folder is listed; the engine leaves them out.
            r"env\Lib",
            r"env\pyvenv.cfg",
            "js",
            r"js\dist",
            r"js\package.json",
            "plain",
            r"plain\target",
            r"plain\target\notes.txt",
            "rust",
            r"rust\Cargo.toml",
            r"rust\src",
            r"rust\src\main.rs",
            r"rust\target",
            "views",
            r"views\0123456789abcdef0123456789abcdef.php",
            r"views\sub",
            "web",
            r"web\.git",
            r"web\node_modules",
        ]
    );
    let off = Exclusions { smart: false, ..Default::default() };
    let all = listed(&WalkOptions { exclusions: &off, ..Default::default() });
    assert!(all.contains(&r"web\node_modules\dep\index.js".to_string()));
    assert!(all.contains(&r"rust\target\debug\x.exe".to_string()));
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn walk_stops_when_cancelled() {
    let t = Temp::new("cancel");
    for i in 0..300 {
        t.file(&format!(r"d{i}\f"));
    }
    let source = CancelSource::default();
    let token = source.next();
    source.next();
    let mut sink = Collect::default();
    let start = Instant::now();
    let outcome = walk::walk(&t.info(), &WalkOptions::default(), &mut sink, &|_| {}, &token).unwrap();
    assert!(!outcome.complete);
    assert!(sink.0.len() < 600);
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn walk_of_a_missing_root_is_an_error() {
    let t = Temp::new("gone");
    let info = t.info();
    fs::remove_dir(&t.0).unwrap();
    let mut sink = Collect::default();
    assert!(walk::walk(&info, &WalkOptions::default(), &mut sink, &|_| {}, &CancelToken::never()).is_err());
}

// ---- volumes ---------------------------------------------------------------------------------

#[test]
fn folder_paths_are_normalized() {
    for (input, expected) in [
        (r"C:\", Some("C:")),
        ("E:/Shared/", Some(r"E:\Shared")),
        (r"\\?\E:\x", Some(r"E:\x")),
        (r"\\nas\media\", Some(r"\\nas\media")),
        (r"\\?\UNC\nas\media", Some(r"\\nas\media")),
        (r"\\nas", None),
        ("relative", None),
        ("C:relative", None),
        (r"C:\a\..\b", None),
        (r"\\.\C:", None),
    ] {
        assert_eq!(normalized(input).as_deref(), expected, "{input}");
    }
}

#[test]
fn volumes_are_listed() {
    let volumes = list_volumes();
    assert!(!volumes.is_empty());
    for v in &volumes {
        println!("{v:?}");
        assert!(v.root.len() == 2 && (v.network || !v.file_system.is_empty()) && v.root_id != 0);
    }
    let mut keys: Vec<_> = volumes.iter().map(|v| v.key).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), volumes.len());
    assert_eq!(volumes, list_volumes());
}

// ---- watch -----------------------------------------------------------------------------------

struct Watch {
    provider: WalkProvider,
    root: FileId,
}

impl Watch {
    fn new(t: &Temp, exclusions: Exclusions, extended: bool) -> Watch {
        let info = t.info();
        let mut watcher = Watcher::new(info.clone(), &exclusions);
        watcher.extended = extended;
        let root = info.root_id;
        let mut provider = WalkProvider::with_stream(info, exclusions, watcher);
        let mut sink = Collect::default();
        let outcome = provider.scan(&mut sink, &|_| {}, &CancelToken::never()).unwrap();
        assert_eq!((outcome.cursor, outcome.complete), (None, true));
        Watch { provider, root }
    }

    fn poll(&mut self, out: &mut Vec<Change>, timeout_ms: u64) -> PollOutcome {
        self.provider
            .poll(&mut Cursor::default(), out, Duration::from_millis(timeout_ms), &CancelToken::never())
            .unwrap()
    }

    /// Everything until the folder is quiet.
    fn changes(&mut self) -> Vec<Change> {
        let mut out = Vec::new();
        assert_eq!(self.poll(&mut out, 3000), PollOutcome::Ok);
        loop {
            let before = out.len();
            assert_eq!(self.poll(&mut out, 150), PollOutcome::Ok);
            if out.len() == before {
                return out;
            }
        }
    }
}

fn upserted(changes: &[Change], at: &str) -> bool {
    changes.iter().any(|c| matches!(c, Change::UpsertPath { path, .. } if *path == wide(at)))
}

fn deleted(changes: &[Change], at: &str) -> bool {
    changes.iter().any(|c| matches!(c, Change::DeletePath { path } if *path == wide(at)))
}

fn moved<'a>(changes: &'a [Change], name: &str) -> Option<&'a index_engine::OwnedEntry> {
    changes.iter().find_map(|c| match c {
        Change::Upsert(e) if e.name == wide(name) => Some(e),
        _ => None,
    })
}

#[test]
fn watcher_reports_create_rename_move_delete() {
    let t = Temp::new("watch");
    let outside = Temp::new("outside");
    outside.file(r"incoming\sub\f.txt");
    t.file(r"folder\kept.txt");
    fs::create_dir(t.0.join("target")).unwrap();
    let mut w = Watch::new(&t, Exclusions::default(), true);

    fs::write(t.0.join(r"folder\new.txt"), b"hello").unwrap();
    let c = w.changes();
    let entry = c
        .iter()
        .rev()
        .find_map(|c| match c {
            Change::UpsertPath { path, entry } if *path == wide(r"folder\new.txt") => Some(entry),
            _ => None,
        })
        .unwrap();
    assert_eq!((entry.size, entry.name.clone()), (Some(5), wide("new.txt")));
    assert_eq!(entry.id, true_id(&t.0.join(r"folder\new.txt")));

    let folder = true_id(&t.0.join("folder"));
    fs::rename(t.0.join("folder"), t.0.join("renamed")).unwrap();
    let c = w.changes();
    let e = moved(&c, "renamed").expect("rename keeps the id");
    assert_eq!((e.id, e.parent), (folder, w.root));
    assert!(!deleted(&c, "folder"), "{c:?}");

    fs::rename(t.0.join("renamed"), t.0.join(r"target\renamed")).unwrap();
    let c = w.changes();
    let e = moved(&c, "renamed").expect("move keeps the id");
    assert_eq!((e.id, e.parent), (folder, true_id(&t.0.join("target"))));
    assert!(!deleted(&c, "renamed"), "{c:?}");

    fs::rename(outside.0.join("incoming"), t.0.join("incoming")).unwrap();
    let c = w.changes();
    assert!(
        upserted(&c, "incoming") && upserted(&c, r"incoming\sub") && upserted(&c, r"incoming\sub\f.txt"),
        "{c:?}"
    );

    fs::rename(t.0.join("incoming"), outside.0.join("gone")).unwrap();
    assert!(deleted(&w.changes(), "incoming"));
    fs::remove_file(t.0.join(r"target\renamed\new.txt")).unwrap();
    assert!(deleted(&w.changes(), r"target\renamed\new.txt"));
}

#[test]
fn watcher_without_extended_records() {
    let t = Temp::new("basic");
    t.file(r"folder\kept.txt");
    let mut w = Watch::new(&t, Exclusions::default(), false);
    fs::write(t.0.join("new.txt"), b"hello").unwrap();
    assert!(upserted(&w.changes(), "new.txt"));
    fs::rename(t.0.join("folder"), t.0.join("renamed")).unwrap();
    let c = w.changes();
    assert!(deleted(&c, "folder"), "{c:?}");
    assert!(upserted(&c, "renamed") && upserted(&c, r"renamed\kept.txt"), "{c:?}");
    fs::remove_file(t.0.join("new.txt")).unwrap();
    assert!(deleted(&w.changes(), "new.txt"));
}

#[test]
fn watcher_leaves_excluded_folders_out() {
    let t = Temp::new("watchx");
    t.file(r"node_modules\a");
    let exclusions =
        Exclusions { paths: Vec::new(), names: vec!["node_modules".into()], ..Default::default() };
    let mut w = Watch::new(&t, exclusions, true);
    t.file(r"node_modules\b");
    t.file("seen");
    let c = w.changes();
    assert!(upserted(&c, "seen") && !upserted(&c, r"node_modules\b"), "{c:?}");
    // Leaving the excluded name brings the contents in.
    fs::rename(t.0.join("node_modules"), t.0.join("vendor")).unwrap();
    let c = w.changes();
    assert!(upserted(&c, r"vendor\a") && upserted(&c, r"vendor\b"), "{c:?}");
}

#[test]
fn watcher_stays_out_of_closed_folders() {
    let t = Temp::new("watchc");
    t.file(r"node_modules\a");
    t.file(r"build\kept.txt");
    let mut w = Watch::new(&t, Exclusions::default(), true);
    t.file(r"node_modules\b");
    t.file("seen");
    let c = w.changes();
    assert!(upserted(&c, "seen") && !upserted(&c, r"node_modules\b"), "{c:?}");
    // Renamed to an ordinary name, what was never indexed is listed.
    fs::rename(t.0.join("node_modules"), t.0.join("plain")).unwrap();
    let c = w.changes();
    assert!(upserted(&c, r"plain\a") && upserted(&c, r"plain\b"), "{c:?}");
    // So is a folder that may have been closed by what was beside it.
    fs::rename(t.0.join("build"), t.0.join("output")).unwrap();
    let c = w.changes();
    assert!(upserted(&c, r"output\kept.txt"), "{c:?}");
}

#[test]
fn watcher_overflow_is_lost_then_recovers() {
    let t = Temp::new("overflow");
    let mut w = Watch::new(&t, Exclusions::default(), true);
    for i in 0..3000 {
        fs::write(t.0.join(format!("{i:04}-{}", "x".repeat(100))), b"").unwrap();
    }
    let mut out = Vec::new();
    let lost = (0..20).any(|_| w.poll(&mut out, 100) == PollOutcome::Lost);
    assert!(lost, "{} changes", out.len());
    while {
        let before = out.len();
        w.poll(&mut out, 200);
        out.len() != before
    } {}
    t.file("after");
    assert!(upserted(&w.changes(), "after"));
}

#[test]
fn watcher_goes_offline_and_comes_back() {
    let t = Temp::new("offline");
    let mut w = Watch::new(&t, Exclusions::default(), true);
    fs::remove_dir(&t.0).unwrap();
    let mut out = Vec::new();
    assert!((0..20).any(|_| w.poll(&mut out, 100) == PollOutcome::Offline));
    fs::create_dir(&t.0).unwrap();
    assert!((0..60).any(|_| w.poll(&mut out, 100) == PollOutcome::Lost));
    t.file("back");
    assert!(upserted(&w.changes(), "back"));
}

#[test]
fn poll_returns_soon_after_cancel() {
    let t = Temp::new("pollcancel");
    let mut w = Watch::new(&t, Exclusions::default(), true);
    let source = CancelSource::default();
    let token = source.next();
    // What the engine does for its workers.
    let interrupter = Interrupter::default();
    interrupter.install();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            source.next();
            interrupter.fire();
        });
        let start = Instant::now();
        let outcome = w
            .provider
            .poll(&mut Cursor::default(), &mut Vec::new(), Duration::from_secs(30), &token)
            .unwrap();
        assert_eq!(outcome, PollOutcome::Ok);
        assert!(start.elapsed() < Duration::from_millis(200), "{:?}", start.elapsed());
    });
}

#[test]
fn a_wait_ends_only_for_its_io_its_deadline_or_a_real_cancel() {
    let wake = Wake::new().unwrap();
    let source = CancelSource::default();
    let token = source.next();
    let interrupter = Interrupter::default();
    interrupter.install();
    std::thread::scope(|s| {
        s.spawn(|| {
            // A late call for an older token: the wait goes on.
            std::thread::sleep(Duration::from_millis(50));
            interrupter.fire();
        });
        let start = Instant::now();
        assert!(!wake.wait(None, start + Duration::from_millis(300), &token).unwrap());
        assert!(start.elapsed() >= Duration::from_millis(300), "{:?}", start.elapsed());
    });
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            source.next();
            interrupter.fire();
        });
        let start = Instant::now();
        assert!(!wake.wait(None, start + Duration::from_secs(30), &token).unwrap());
        assert!(start.elapsed() < Duration::from_millis(150), "{:?}", start.elapsed());
    });
}

#[test]
fn changes_during_the_scan_are_kept() {
    let t = Temp::new("during");
    for i in 0..50 {
        t.file(&format!(r"d{i}\f"));
    }
    let info = t.info();
    let mut watcher = Watcher::new(info.clone(), &Exclusions::default());
    watcher.head().unwrap();
    t.file("made-while-scanning");
    watcher.pump();
    let mut out = Vec::new();
    let outcome = watcher
        .poll(&mut Cursor::default(), &mut out, Duration::from_secs(2), &CancelToken::never())
        .unwrap();
    assert_eq!(outcome, PollOutcome::Ok);
    assert!(upserted(&out, "made-while-scanning"));
}

// ---- benchmark -------------------------------------------------------------------------------

fn variants() -> Vec<(&'static str, Method)> {
    let m = |open, class, kib: usize| Method { open, class, buffer: kib * 1024 };
    use Class::*;
    use Open::*;
    vec![
        ("rel  NtQueryDirectoryFile IdFull  64K", m(Relative, IdFull, 64)),
        ("rel  NtQueryDirectoryFile IdFull 128K", m(Relative, IdFull, 128)),
        ("rel  NtQueryDirectoryFile IdFull 256K", m(Relative, IdFull, 256)),
        ("rel  NtQueryDirectoryFile IdFull  16K", m(Relative, IdFull, 16)),
        ("rel  NtQueryDirectoryFileEx IdFull 64K", m(Relative, IdFullEx, 64)),
        ("rel  NtQueryDirectoryFile Full(no id) 64K", m(Relative, Full, 64)),
        ("rel  GetFileInformationByHandleEx IdBoth 64K", m(Relative, Win32IdBoth, 64)),
        ("rel  GetFileInformationByHandleEx IdExtd 64K", m(Relative, Win32IdExtd, 64)),
        ("rel  GetFileInformationByHandleEx Full(no id) 64K", m(Relative, Win32Full, 64)),
        ("path NtQueryDirectoryFile IdFull 64K", m(Path, IdFull, 64)),
        ("byid NtQueryDirectoryFile IdFull 64K", m(ById, IdFull, 64)),
    ]
}

struct Count(u64, u64);

impl EntrySink for Count {
    fn push(&mut self, e: RawEntry<'_>) {
        self.0 += 1;
        self.1 += e.name.len() as u64;
    }
}

/// Read only: names and metadata. Look for entries/s per line. `FYNDER_WALK_QUICK`
/// leaves the variants and thread counts out. The first line is the first walk of
/// this process, not of a cold cache.
#[test]
#[ignore = "benchmark over a real drive; set FYNDER_WALK_ROOT"]
fn benchmark_walk() {
    let root = std::env::var("FYNDER_WALK_ROOT").expect("FYNDER_WALK_ROOT");
    let info = folder_root(&root).unwrap();
    let auto = walk::auto_threads(&info, false);
    println!("{} {} auto threads {auto}", info.root, info.file_system);
    let time = |label: &str, method: Method, threads: usize| {
        let mut sink = Count(0, 0);
        let start = Instant::now();
        let next = std::cell::Cell::new(200_000);
        let outcome = walk::run(
            &info,
            &WalkOptions { threads, ..Default::default() },
            method,
            &mut sink,
            // A spinning disk can take many minutes; show that it moves.
            &|n| {
                if n >= next.get() {
                    println!("  .. {n} entries at {:.0}s", start.elapsed().as_secs_f64());
                    next.set(n + 200_000);
                }
            },
            &CancelToken::never(),
            &mut || {},
        )
        .unwrap();
        let secs = start.elapsed().as_secs_f64();
        println!(
            "{label:<50} t={threads:<2} entries={} skipped={} complete={} secs={secs:.2} rate={:.0}/s",
            sink.0,
            outcome.skipped,
            outcome.complete,
            sink.0 as f64 / secs
        );
    };
    time("first default", Method::default(), auto);
    time("repeat default", Method::default(), auto);
    if std::env::var_os("FYNDER_WALK_QUICK").is_some() {
        return;
    }
    for round in 1..=2 {
        println!("-- variants, round {round}");
        for (name, method) in variants() {
            time(name, method, auto);
        }
    }
    println!("-- threads");
    for threads in [1, 4, 8, 16, 32, 48, 64] {
        time("default", Method::default(), threads);
    }
}

// ---- one walk per disk -----------------------------------------------------------------------

/// A stream whose `head`, the first thing done with the disk held, is up to the test.
struct Probe<F>(F);

impl<F: FnMut() -> io::Result<()> + Send> ChangeStream for Probe<F> {
    fn head(&mut self) -> io::Result<Option<Cursor>> {
        (self.0)().map(|()| None)
    }
    fn poll(
        &mut self,
        _: &mut Cursor,
        _: &mut Vec<Change>,
        _: Duration,
        _: &CancelToken,
    ) -> io::Result<PollOutcome> {
        Ok(PollOutcome::Ok)
    }
}

fn on_disk<F: FnMut() -> io::Result<()> + Send>(
    t: &Temp,
    disk: fn(&VolumeInfo) -> Option<u32>,
    head: F,
) -> Composite<Probe<F>> {
    let mut composite = Composite::with_stream(t.info(), Exclusions::default(), Probe(head));
    composite.disk_of = disk;
    composite
}

fn scan<P: Provider>(provider: &mut P, cancel: &CancelToken) -> ScanOutcome {
    provider.scan(&mut Collect::default(), &|_| {}, cancel).unwrap()
}

#[test]
fn walks_of_one_disk_do_not_overlap() {
    let t = Temp::new("onedisk");
    let (active, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                let mut provider = on_disk(
                    &t,
                    |_| Some(900_001),
                    || {
                        most.fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        Ok(())
                    },
                );
                // The last report comes after the walk, still with the disk held.
                let leave = |_| {
                    std::thread::sleep(Duration::from_millis(100));
                    active.fetch_sub(1, Ordering::SeqCst);
                };
                let outcome = provider.scan(&mut Collect::default(), &leave, &CancelToken::never()).unwrap();
                assert!(outcome.complete);
            });
        }
    });
    assert_eq!(most.into_inner(), 1);
}

#[test]
fn walks_of_two_disks_run_together() {
    let t = Temp::new("twodisks");
    let inside = AtomicUsize::new(0);
    let meet = || {
        inside.fetch_add(1, Ordering::SeqCst);
        let start = Instant::now();
        while inside.load(Ordering::SeqCst) < 2 {
            assert!(start.elapsed() < Duration::from_secs(5), "the other walk is held back");
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    };
    let disks: [fn(&VolumeInfo) -> Option<u32>; 2] = [|_| Some(900_002), |_| Some(900_003)];
    std::thread::scope(|s| {
        for disk in disks {
            let (t, meet) = (&t, &meet);
            s.spawn(move || scan(&mut on_disk(t, disk, meet), &CancelToken::never()));
        }
    });
}

#[test]
fn a_scan_cancelled_while_waiting_has_not_started() {
    const DISK: u32 = 900_004;
    let t = Temp::new("waiting");
    let heads = AtomicUsize::new(0);
    let mut provider = on_disk(
        &t,
        |_| Some(DISK),
        || {
            heads.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    );
    let held = DISKS.acquire(DISK, false, &CancelToken::never()).unwrap();
    let source = CancelSource::default();
    let token = source.next();
    std::thread::scope(|s| {
        let waiter = s.spawn(|| scan(&mut provider, &token));
        while DISKS.waiting(DISK) == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        let start = Instant::now();
        source.next();
        let outcome = waiter.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
        assert!(!outcome.complete);
    });
    assert_eq!(heads.load(Ordering::SeqCst), 0);
    drop(held);
    assert!(scan(&mut provider, &CancelToken::never()).complete);
    assert_eq!(heads.load(Ordering::SeqCst), 1);
    // A folder that is listed for a live change does not wait.
    let _held = DISKS.acquire(DISK, false, &CancelToken::never()).unwrap();
    let path: Vec<u16> = wide(&format!(r"{}\x", provider.info().root));
    t.file(r"x\f");
    provider.scan_folder(&path, 1, &mut Collect::default(), &CancelToken::never()).unwrap();
}

/// What the index has in a folder that nobody may look into must not go when the folder above is read again.
#[test]
fn a_folder_that_can_not_be_read_is_named() {
    let t = Temp::new("shut");
    t.file(r"x\open\a");
    t.file(r"x\shut\b");
    let mut provider = on_disk(&t, |_| None, || Ok(()));
    let root = provider.info().root.clone();
    let shut = format!(r"{root}\x\shut");
    let access = |change: &[&str]| {
        let out = std::process::Command::new("icacls").arg(&shut).args(change).output().unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    access(&["/deny", "*S-1-1-0:(RD)"]);
    let mut got = Collect::default();
    let path: Vec<u16> = wide(&format!(r"{root}\x"));
    let read = provider.scan_folder(&path, 1, &mut got, &CancelToken::never());
    access(&["/remove:d", "*S-1-1-0"]);
    read.unwrap();
    let names: Vec<String> = got.paths(1).into_keys().collect();
    assert_eq!(names, ["open", r"open\a", "shut"]);
    assert_eq!(got.1, [got.paths(1)["shut"].id]);
    let gone: Vec<u16> = wide(&format!(r"{root}\not there"));
    assert!(provider.scan_folder(&gone, 1, &mut Collect::default(), &CancelToken::never()).is_err());
}

#[test]
fn a_failing_or_panicking_scan_gives_the_disk_back() {
    const DISK: u32 = 900_005;
    let t = Temp::new("givesback");
    let mut failing = on_disk(&t, |_| Some(DISK), || Err(io::ErrorKind::Other.into()));
    assert!(failing.scan(&mut Collect::default(), &|_| {}, &CancelToken::never()).is_err());
    assert!(!DISKS.busy(DISK));
    let mut panicking = on_disk(&t, |_| Some(DISK), || panic!("on purpose"));
    let run = std::panic::AssertUnwindSafe(|| scan(&mut panicking, &CancelToken::never()));
    assert!(std::panic::catch_unwind(run).is_err());
    assert!(!DISKS.busy(DISK));
    // In the middle of a walk, with its threads running.
    t.file("f");
    let mut provider = on_disk(&t, |_| Some(DISK), || Ok(()));
    let run = std::panic::AssertUnwindSafe(|| {
        provider.scan(&mut Collect::default(), &|_| panic!("on purpose"), &CancelToken::never())
    });
    assert!(std::panic::catch_unwind(run).is_err());
    assert!(!DISKS.busy(DISK));
}

#[test]
fn a_full_scan_does_not_wait_for_a_check_of_another_volume() {
    const DISK: u32 = 900_006;
    let (a, b) = (Temp::new("running-check"), Temp::new("new-full"));
    let (started, running) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let count = AtomicUsize::new(0);
    let gave_up = &count;
    std::thread::scope(|s| {
        s.spawn(|| {
            // A long check: it holds its permit until the full scan is through. The limit only
            // keeps a failing test from hanging.
            let mut check = on_disk(
                &a,
                |_| Some(DISK),
                move || {
                    started.send(()).unwrap();
                    if released.recv_timeout(Duration::from_secs(10)).is_err() {
                        gave_up.fetch_add(1, Ordering::SeqCst);
                    }
                    Ok(())
                },
            );
            check.quiet(true);
            scan(&mut check, &CancelToken::never());
        });
        running.recv().unwrap();
        let mut full = on_disk(&b, |_| Some(DISK), || Ok(()));
        assert!(scan(&mut full, &CancelToken::never()).complete);
        let waited = gave_up.load(Ordering::SeqCst);
        release.send(()).unwrap();
        assert_eq!(waited, 0, "the full scan waited for the check");
    });
    assert!(!DISKS.busy(DISK));
}

// ---- background and batches ------------------------------------------------------------------

#[test]
fn a_huge_folder_and_a_quiet_scan_find_everything() {
    let t = Temp::new("huge");
    for i in 0..9000 {
        t.file(&format!(r"one\{i}"));
    }
    let mut provider = on_disk(&t, |_| None, || Ok(()));
    for checking in [false, true] {
        provider.quiet(checking);
        let mut sink = Collect::default();
        assert!(provider.scan(&mut sink, &|_| {}, &CancelToken::never()).unwrap().complete);
        assert_eq!(sink.paths(provider.info().root_id).len(), 9001);
    }
    assert!((2..=4).contains(&walk::auto_threads(provider.info(), true)));
}

#[test]
fn background_mode_is_entered_and_left() {
    let set = |mode| {
        // SAFETY: changes only the calling thread.
        unsafe { SetThreadPriority(GetCurrentThread(), mode) }.is_ok()
    };
    std::thread::spawn(move || {
        let guard = walk::Background::begin(true);
        assert!(!set(THREAD_MODE_BACKGROUND_BEGIN), "already in background mode");
        drop(guard);
        assert!(set(THREAD_MODE_BACKGROUND_BEGIN), "left again");
        assert!(set(THREAD_MODE_BACKGROUND_END));
        drop(walk::Background::begin(false));
        assert!(!set(THREAD_MODE_BACKGROUND_END), "never entered");
    })
    .join()
    .unwrap();
}

// ---- bounded polls ---------------------------------------------------------------------------

/// Polls until quiet, checking that no poll gives more than `most`.
fn polls(watcher: &mut Watcher, most: usize) -> (Vec<Change>, usize) {
    let (mut all, mut count, mut quiet) = (Vec::new(), 0, 0);
    while quiet < 3 {
        let mut out = Vec::new();
        let outcome = watcher
            .poll(&mut Cursor::default(), &mut out, Duration::from_millis(100), &CancelToken::never())
            .unwrap();
        assert_eq!(outcome, PollOutcome::Ok);
        assert!(out.len() <= most, "{} changes in one poll", out.len());
        quiet = if out.is_empty() { quiet + 1 } else { 0 };
        count += usize::from(!out.is_empty());
        all.append(&mut out);
    }
    (all, count)
}

#[test]
fn one_poll_hands_out_a_bounded_number_of_changes() {
    let t = Temp::new("bounded");
    let mut watcher = Watcher::new(t.info(), &Exclusions::default());
    watcher.limit = 100;
    watcher.head().unwrap();
    for i in 0..1000 {
        fs::write(t.0.join(format!("{i:04}")), b"x").unwrap();
        if i % 20 == 19 {
            watcher.pump();
        }
    }
    // 100, plus the read that reached it, plus one more after a removal (there is none here).
    let (all, count) = polls(&mut watcher, 250);
    assert!(count >= 4, "{count}");
    assert!((0..1000).all(|i| upserted(&all, &format!("{i:04}"))));
}

#[test]
fn a_folder_moved_in_is_listed_over_several_polls_and_follows_a_rename() {
    let t = Temp::new("moved-in");
    let outside = Temp::new("moved-from");
    for d in 0..6 {
        for i in 0..100 {
            outside.file(&format!(r"top\d{d}\{i:03}"));
        }
    }
    let mut watcher = Watcher::new(t.info(), &Exclusions::default());
    watcher.limit = 50;
    watcher.head().unwrap();
    fs::rename(outside.0.join("top"), t.0.join("top")).unwrap();
    let mut first = Vec::new();
    watcher.poll(&mut Cursor::default(), &mut first, Duration::from_secs(3), &CancelToken::never()).unwrap();
    // The folder, its six folders, and no more than the folder that reached the limit.
    assert!(!first.is_empty() && first.len() <= 1 + 6 + 100, "{}", first.len());
    fs::rename(t.0.join("top"), t.0.join("new")).unwrap();
    let (rest, count) = polls(&mut watcher, 250);
    assert!(count >= 4, "{count}");
    for d in 0..6 {
        for i in 0..100 {
            let at = |top| format!(r"{top}\d{d}\{i:03}");
            assert!(upserted(&first, &at("top")) || upserted(&rest, &at("new")), "{}", at("new"));
        }
    }
}

// ---- walks of real volumes -------------------------------------------------------------------

/// Read only, and prints drive letters and counts only. `FYNDER_WALK_ROOTS`: `D:,E:`.
/// `FYNDER_WALK_PLAN`: a list of `full` or `check` (one after another, background for `check`) and
/// `together`. `FYNDER_WALK_CAP`: seconds after which the whole run stops.
#[test]
#[ignore = "walks real drives; set FYNDER_WALK_ROOTS"]
fn benchmark_volumes() {
    let roots = std::env::var("FYNDER_WALK_ROOTS").expect("FYNDER_WALK_ROOTS");
    let plan = std::env::var("FYNDER_WALK_PLAN").unwrap_or_else(|_| "full".into());
    let cap = std::env::var("FYNDER_WALK_CAP").ok().and_then(|s| s.parse().ok()).unwrap_or(600);
    let infos: Vec<VolumeInfo> = roots.split(',').map(|r| folder_root(r).unwrap()).collect();
    let source = CancelSource::default();
    let token = source.next();
    let (done, finished) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|s| {
        let stopper = &source;
        s.spawn(move || {
            if finished.recv_timeout(Duration::from_secs(cap)).is_err() {
                stopper.next();
            }
        });
        let one = |info: &VolumeInfo, background| {
            let mut sink = Count(0, 0);
            let start = Instant::now();
            let options = WalkOptions { background, ..Default::default() };
            let threads = walk::auto_threads(info, background);
            let outcome = walk::walk(info, &options, &mut sink, &|_| {}, &token).unwrap();
            let secs = start.elapsed().as_secs_f64();
            println!(
                "  {} threads={threads} entries={} name units={} skipped={} complete={} secs={secs:.1} rate={:.0}/s",
                info.root,
                sink.0,
                sink.1,
                outcome.skipped,
                outcome.complete,
                sink.0 as f64 / secs
            );
        };
        for step in plan.split(',') {
            println!("{step}");
            let start = Instant::now();
            if step == "together" {
                std::thread::scope(|s| {
                    for info in &infos {
                        s.spawn(|| one(info, false));
                    }
                });
            } else {
                infos.iter().for_each(|info| one(info, step == "check"));
            }
            println!("{step} total {:.1}s", start.elapsed().as_secs_f64());
        }
        let _ = done.send(());
    });
    println!("longest queue of pending folders: {}", PEAK_QUEUE.load(Ordering::Relaxed));
}
