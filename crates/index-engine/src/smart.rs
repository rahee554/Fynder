//! "Closed folders": which folders are found but not read into, and which files are left out: the
//! run-time files of a program and what a compiler makes. This is the one place that decides; the
//! builder, the comparing scan, live changes, the walk and the watcher all ask here. The list for users
//! is in site/docs.html, the one for developers in docs/ARCHITECTURE.md.
//!
//! Names are looked at as they are on disk, ignoring ASCII case, so folded and unfolded names give
//! the same answer.
use std::cell::RefCell;
use std::sync::Arc;

/// Counts up whenever the rules in this file change what an index holds, so that an index made with
/// the old ones is built again (see `Rules::hash`).
pub const VERSION: u32 = 2;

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
    ".svelte-kit",
    ".angular",
    ".turbo",
    ".vite",
    ".expo",
    ".yarn",
    ".nyc_output",
    ".sass-cache",
    ".phpunit.cache",
    ".hypothesis",
    ".eggs",
    "__pypackages__",
    ".ipynb_checkpoints",
    ".cxx",
    ".externalnativebuild",
    "cmakefiles",
    ".stack-work",
    "dist-newstyle",
    ".zig-cache",
    "zig-cache",
    ".bundle",
    ".serverless",
    ".aws-sam",
    ".docusaurus",
    "jspm_packages",
    ".pnp",
    ".nx",
    ".vercel",
    ".netlify",
    ".wrangler",
    ".astro",
    ".swc",
    ".umi",
    ".quasar",
    ".rpt2_cache",
    ".rollup.cache",
    ".esbuild",
    ".webpack",
    "storybook-static",
    ".npm",
    ".bun",
    ".venv",
    "htmlcov",
    ".pytype",
    ".pixi",
    ".rustup",
    ".m2",
    ".ivy2",
    ".kotlin",
    ".konan",
    ".bsp",
    ".metals",
    ".bloop",
    ".scala-build",
    ".cpcache",
    ".shadow-cljs",
    ".nuget",
    ".pub-cache",
    "benchmarkdotnet.artifacts",
    "deriveddata",
    "xcuserdata",
    ".swiftpm",
    "nimcache",
    ".nimcache",
    "zig-out",
    ".cabal",
    ".opam",
    "_opam",
    ".spago",
    "elm-stuff",
    ".pulp-cache",
    ".elixir_ls",
    ".lake",
    ".rproj.user",
    ".dub",
    "__history",
    "__recovery",
    "blib",
    ".pio",
    ".anchor",
    ".godot",
    ".conan",
    ".conan2",
    ".ccache",
    ".sccache",
    "bazel-out",
    "bazel-bin",
    "bazel-testlogs",
    "buck-out",
    ".pants.d",
    "cmake-build-debug",
    "cmake-build-release",
    "cmake-build-relwithdebinfo",
    "cmake-build-minsizerel",
    "meson-private",
    "meson-info",
    "meson-logs",
    "autom4te.cache",
    ".libs",
    ".deps",
    ".sconf_temp",
    ".vagrant",
    ".terragrunt-cache",
    ".scannerwork",
];

/// The same, for names that begin with the name of a project.
const CLOSED_ENDINGS: &[&str] = &[".egg-info"];

/// Bits of evidence.
pub type Marks = u32;

/// Evidence that a file gives about folders, as bits. The first group speaks about folders next to
/// the file, [`OWN`] about the folder that holds it. They are kept in memory only.
mod mark {
    use super::Marks;
    pub const CARGO: Marks = 1;
    /// Maven or sbt.
    pub const JVM: Marks = 2;
    pub const COMPOSER: Marks = 4;
    pub const GOMOD: Marks = 8;
    pub const DOTNET: Marks = 16;
    pub const GRADLE: Marks = 32;
    pub const CMAKE: Marks = 64;
    pub const PUBSPEC: Marks = 128;
    pub const VENV: Marks = 256;
    pub const CACHEDIR: Marks = 512;
    pub const NODE: Marks = 1 << 10;
    pub const PYTHON: Marks = 1 << 11;
    /// A Visual Studio solution or C++ project.
    pub const MSVC: Marks = 1 << 12;
    pub const UNREAL: Marks = 1 << 13;
    pub const MIX: Marks = 1 << 14;
    /// Dune (OCaml) or rebar (Erlang).
    pub const DUNE: Marks = 1 << 15;
    pub const TEMPLATES: Marks = 1 << 16;
    /// IntelliJ, Mill or Foundry: they put what they make in `out`.
    pub const OUT: Marks = 1 << 17;
    pub const RUBY: Marks = 1 << 18;
    pub const ECLIPSE: Marks = 1 << 19;
    pub const HASKELL: Marks = 1 << 20;
    /// Swift packages, CocoaPods and Carthage.
    pub const SWIFT: Marks = 1 << 21;
    pub const DELPHI: Marks = 1 << 22;
    pub const SOLIDITY: Marks = 1 << 23;
    pub const UNITY: Marks = 1 << 24;
    /// Generators of web sites.
    pub const SITE: Marks = 1 << 25;
    pub const RENV: Marks = 1 << 26;
    pub const PURESCRIPT: Marks = 1 << 27;
    /// A file that only a tool writes into what it makes.
    pub const MADE: Marks = 1 << 28;
}

/// A virtual environment of Python, a folder tagged as a cache (<https://bford.info/cachedir/>; Cargo
/// does that with every target folder and with the crates it downloads), a folder of compiled PHP
/// templates, or one with another file that only a tool writes.
pub const OWN: Marks = mark::VENV | mark::CACHEDIR | mark::TEMPLATES | mark::MADE;

/// Folder names that are build output or fetched code only next to the file that says so. `build` is
/// not one beside `package.json`: Electron projects keep their own icons there.
const SIBLINGS: &[(&str, Marks)] = &[
    ("target", mark::CARGO | mark::JVM),
    ("vendor", mark::COMPOSER | mark::GOMOD),
    ("bin", mark::DOTNET | mark::ECLIPSE),
    ("obj", mark::DOTNET),
    ("testresults", mark::DOTNET | mark::MSVC),
    ("build", mark::GRADLE | mark::CMAKE | mark::PUBSPEC | mark::PYTHON),
    ("builddir", mark::CMAKE),
    ("dist", mark::NODE | mark::PYTHON | mark::HASKELL),
    ("out", mark::NODE | mark::OUT),
    (".output", mark::NODE),
    ("coverage", mark::NODE),
    ("debug", mark::MSVC | mark::DELPHI),
    ("release", mark::MSVC | mark::DELPHI),
    ("win32", mark::DELPHI),
    ("win64", mark::DELPHI),
    ("x64", mark::MSVC),
    ("ipch", mark::MSVC),
    ("intermediate", mark::UNREAL),
    ("binaries", mark::UNREAL),
    ("deriveddatacache", mark::UNREAL),
    ("_build", mark::MIX | mark::DUNE),
    ("deps", mark::MIX),
    ("tmp", mark::RUBY),
    (".build", mark::SWIFT),
    ("pods", mark::SWIFT),
    ("carthage", mark::SWIFT),
    ("artifacts", mark::SOLIDITY),
    ("cache", mark::SOLIDITY),
    ("library", mark::UNITY),
    ("temp", mark::UNITY),
    ("logs", mark::UNITY),
    ("_site", mark::SITE),
    ("public", mark::SITE),
    ("renv", mark::RENV),
    ("output", mark::PURESCRIPT),
];

/// What a compiler makes on the way to a program, left out wherever it is, in the folders that stay
/// open (`Policy::keep`) too: those rules are about whole folders, and this one needs no path. Not
/// here are `obj` (also 3D models), `lib`, `pdb`, `d`, `a`, `bin`, `dat`, `map`, `mod` (Fortran, but
/// also music), `cmx` (OCaml, but also drawings) and `idb`, which users have files of their own with.
const COMPILED_EXTS: &[&str] = &[
    "pyc",
    "pyo",
    "class",
    "rlib",
    "rmeta",
    "ilk",
    "tlog",
    "pch",
    "ipch",
    "gch",
    "beam",
    "o",
    "iobj",
    "ipdb",
    "gcno",
    "gcda",
    "dwo",
    "hi",
    "dyn_hi",
    "dyn_o",
    "cmi",
    "cmo",
    "cmt",
    "cmti",
    "cma",
    "cmxa",
    "swiftdoc",
    "swiftmodule",
    "elc",
    "luac",
    "agdai",
    "olean",
    "dcu",
    "tsbuildinfo",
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
    let ends = |e: &&str| {
        name.len().checked_sub(e.len()).is_some_and(|at| name[at..].eq_ignore_ascii_case(e.as_bytes()))
    };
    CLOSED_NAMES.iter().any(|n| name.eq_ignore_ascii_case(n.as_bytes())) || CLOSED_ENDINGS.iter().any(ends)
}

/// The evidence under which a folder of this name is closed; 0 for most names.
pub fn sibling_evidence(name: &[u8]) -> Marks {
    SIBLINGS.iter().find(|s| name.eq_ignore_ascii_case(s.0.as_bytes())).map_or(0, |s| s.1)
}

/// What a file of this name is evidence for. Folders are never evidence.
pub fn marker(name: &[u8]) -> Marks {
    const NAMES: &[(&str, Marks)] = &[
        ("cargo.toml", mark::CARGO),
        ("pom.xml", mark::JVM),
        ("build.sbt", mark::JVM),
        ("project.clj", mark::JVM),
        ("deps.edn", mark::JVM),
        ("build.sc", mark::OUT),
        ("build.mill", mark::OUT),
        (".classpath", mark::ECLIPSE),
        ("package.json", mark::NODE),
        ("setup.py", mark::PYTHON),
        ("setup.cfg", mark::PYTHON),
        ("pyproject.toml", mark::PYTHON),
        ("mix.exs", mark::MIX),
        ("dune-project", mark::DUNE),
        ("rebar.config", mark::DUNE),
        ("composer.json", mark::COMPOSER),
        ("go.mod", mark::GOMOD),
        ("build.gradle", mark::GRADLE),
        ("build.gradle.kts", mark::GRADLE),
        ("cmakelists.txt", mark::CMAKE),
        ("meson.build", mark::CMAKE),
        ("gleam.toml", mark::CMAKE),
        ("gemfile", mark::RUBY),
        ("package.swift", mark::SWIFT),
        ("podfile", mark::SWIFT),
        ("cartfile", mark::SWIFT),
        ("hardhat.config.js", mark::SOLIDITY),
        ("hardhat.config.ts", mark::SOLIDITY),
        ("hardhat.config.cjs", mark::SOLIDITY),
        ("foundry.toml", mark::SOLIDITY | mark::OUT),
        // Unity writes this project itself. Its folder has no other file with a name of its own.
        ("assembly-csharp.csproj", mark::DOTNET | mark::UNITY),
        ("_config.yml", mark::SITE),
        ("hugo.toml", mark::SITE),
        ("hugo.yaml", mark::SITE),
        ("gatsby-config.js", mark::SITE),
        ("gatsby-config.ts", mark::SITE),
        ("renv.lock", mark::RENV),
        ("spago.dhall", mark::PURESCRIPT),
        ("spago.yaml", mark::PURESCRIPT),
        ("asset-manifest.json", mark::MADE),
        ("repositories.config", mark::MADE),
        ("pubspec.yaml", mark::PUBSPEC),
        ("pyvenv.cfg", mark::VENV),
        ("cachedir.tag", mark::CACHEDIR),
    ];
    let ext = crate::rules::ext_of(name);
    let any = |list: &[&str]| list.iter().any(|e| ext.eq_ignore_ascii_case(e.as_bytes()));
    if let Some(n) = NAMES.iter().find(|n| name.eq_ignore_ascii_case(n.0.as_bytes())) {
        return n.1;
    }
    if any(&["csproj", "fsproj", "vbproj"]) {
        return mark::DOTNET;
    }
    if any(&["iml"]) {
        return mark::OUT;
    }
    if any(&["cabal"]) {
        return mark::HASKELL;
    }
    if any(&["dproj"]) {
        return mark::DELPHI;
    }
    if any(&["vcxproj", "sln"]) {
        return mark::MSVC;
    }
    if any(&["uproject"]) {
        return mark::UNREAL;
    }
    if any(&["php"]) && starts_with_hash(name) {
        return mark::TEMPLATES;
    }
    0
}

/// The name of a compiled template of Laravel, Twig or Smarty: a hash of at least 32 hex digits,
/// alone or followed by `_` or `.` and more.
fn starts_with_hash(name: &[u8]) -> bool {
    let digits = name.iter().take_while(|b| b.is_ascii_hexdigit()).count();
    digits >= 32 && matches!(name.get(digits), Some(b'.' | b'_'))
}

pub fn is_compiled_file(name: &[u8]) -> bool {
    let ext = crate::rules::ext_of(name);
    !ext.is_empty() && COMPILED_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e.as_bytes()))
}

pub fn is_runtime_file(name: &[u8]) -> bool {
    let ext = crate::rules::ext_of(name);
    !ext.is_empty() && RUNTIME_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e.as_bytes()))
}

/// What the files directly in one folder say about it and about the folders next to them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Census {
    pub markers: Marks,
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
