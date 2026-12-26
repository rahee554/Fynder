//! "Closed folders": which folders are found but not read into, and which run-time files of a program
//! are left out. This is the one place that decides; the builder, the comparing scan, live changes,
//! the walk and the watcher all ask here. See docs/ARCHITECTURE.md.
//!
//! Names are looked at as they are on disk, ignoring ASCII case, so folded and unfolded names give
//! the same answer.
use std::cell::RefCell;
use std::sync::Arc;

/// Folder names that only tools use for what they make or fetch themselves. A name that a user may
/// give to a folder of their own (`target`, `build`, `bin`, `vendor`, `cache`, `env`) is not here.
const CLOSED_NAMES: &[&str] = &[
    "node_modules",
    "bower_components",
    ".git",
    ".svn",
    ".hg",
    "__pycache__",
    "site-packages",
    ".gradle",
    ".dart_tool",
    ".next",
    ".nuxt",
    ".tox",
    ".nox",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".pnpm-store",
    ".parcel-cache",
    ".terraform",
    ".vs",
];

/// Evidence that a file gives about folders, as bits. The first group speaks about folders next to
/// the file, [`OWN`] about the folder that holds it.
mod mark {
    pub const CARGO: u16 = 1;
    pub const POM: u16 = 2;
    pub const COMPOSER: u16 = 4;
    pub const GOMOD: u16 = 8;
    pub const DOTNET: u16 = 16;
    pub const GRADLE: u16 = 32;
    pub const CMAKE: u16 = 64;
    pub const PUBSPEC: u16 = 128;
    pub const VENV: u16 = 256;
    pub const CACHEDIR: u16 = 512;
}

/// A virtual environment of Python, or a folder tagged as a cache (<https://bford.info/cachedir/>).
pub const OWN: u16 = mark::VENV | mark::CACHEDIR;

/// Folder names that are build output or fetched code only next to the file that says so.
const SIBLINGS: &[(&str, u16)] = &[
    ("target", mark::CARGO | mark::POM),
    ("vendor", mark::COMPOSER | mark::GOMOD),
    ("bin", mark::DOTNET),
    ("obj", mark::DOTNET),
    ("build", mark::GRADLE | mark::CMAKE | mark::PUBSPEC),
];

/// Files that a program loads and a user does not open. Left out below a program package only.
/// Nothing that can be a document, picture, archive, medium or source is here; neither are `dat`,
/// `bin` and `pdb`, which users have files of their own with.
const RUNTIME_EXTS: &[&str] = &[
    "dll", "pyd", "so", "dylib", "mui", "pak", "ocx", "drv", "cpl", "sys", "nls", "winmd", "pri", "cat",
    "manifest", "node",
];

/// Run-time files directly in a folder with a program that make it a program package. A small tool
/// with a handful of libraries is left as it is: there is little to save, and a folder where the user
/// collected some files must not count.
pub const PACKAGE_MIN_RUNTIME: u32 = 20;

/// May be closed by its name alone.
pub fn closed_by_name(name: &[u8]) -> bool {
    CLOSED_NAMES.iter().any(|n| name.eq_ignore_ascii_case(n.as_bytes()))
}

/// The evidence under which a folder of this name is closed; 0 for most names.
pub fn sibling_evidence(name: &[u8]) -> u16 {
    SIBLINGS.iter().find(|s| name.eq_ignore_ascii_case(s.0.as_bytes())).map_or(0, |s| s.1)
}

/// What a file of this name is evidence for. Folders are never evidence.
pub fn marker(name: &[u8]) -> u16 {
    const NAMES: &[(&str, u16)] = &[
        ("cargo.toml", mark::CARGO),
        ("pom.xml", mark::POM),
        ("composer.json", mark::COMPOSER),
        ("go.mod", mark::GOMOD),
        ("build.gradle", mark::GRADLE),
        ("build.gradle.kts", mark::GRADLE),
        ("cmakelists.txt", mark::CMAKE),
        ("pubspec.yaml", mark::PUBSPEC),
        ("pyvenv.cfg", mark::VENV),
        ("cachedir.tag", mark::CACHEDIR),
    ];
    let ext = crate::rules::ext_of(name);
    if [&b"csproj"[..], b"fsproj", b"vbproj"].iter().any(|e| ext.eq_ignore_ascii_case(e)) {
        return mark::DOTNET;
    }
    NAMES.iter().find(|n| name.eq_ignore_ascii_case(n.0.as_bytes())).map_or(0, |n| n.1)
}

pub fn is_runtime_file(name: &[u8]) -> bool {
    let ext = crate::rules::ext_of(name);
    !ext.is_empty() && RUNTIME_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e.as_bytes()))
}

/// What the files directly in one folder say about it and about the folders next to them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Census {
    pub markers: u16,
    runtime: u32,
    program: bool,
}

impl Census {
    /// Takes one file (not a folder) of the folder.
    pub fn add(&mut self, name: &[u8]) {
        self.markers |= marker(name);
        self.runtime += u32::from(is_runtime_file(name));
        self.program |= crate::rules::ext_of(name).eq_ignore_ascii_case(b"exe");
    }
    pub fn is_package(&self) -> bool {
        self.program && self.runtime >= PACKAGE_MIN_RUNTIME
    }
    /// Nothing that any rule asks about.
    pub fn is_empty(&self) -> bool {
        *self == Census::default()
    }
}

/// The rules of the engine that a source needs, to leave unread what the engine would drop.
#[derive(Debug, Default)]
pub struct Policy {
    pub on: bool,
    /// Folders (absolute) that are never closed, nor the folders on the way to them.
    pub keep: Vec<String>,
}

thread_local!(static CURRENT: RefCell<Option<Arc<Policy>>> = const { RefCell::new(None) });

/// Set by the engine on each worker thread, which is where providers are called.
pub(crate) fn install(policy: Arc<Policy>) {
    CURRENT.set(Some(policy));
}

/// The policy of the engine whose worker this thread is; `None` on other threads.
pub fn policy() -> Option<Arc<Policy>> {
    CURRENT.with_borrow(Clone::clone)
}
