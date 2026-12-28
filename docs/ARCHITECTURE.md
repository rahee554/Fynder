<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Architecture

Describes the tree at 96756b7. Decisions are in docs/DECISIONS.md; where this page and the code disagree, the code is right and the page should be fixed.

## Shape
- One per-user process (`crates/app`). It has a native Slint UI thread and worker threads. No always-on service. No network listener. No telemetry.
- Updates ([UPDATE.md](UPDATE.md)): a short-lived second process does all network work, so the one in the tray never loads that code.
- The only elevated code is the "turbo scan" helper: a short-lived copy of the same exe, started after one UAC prompt for all drives, that reads the MFT and streams entries back over named pipes restricted to the user (`windows-platform/src/ntfs/elevated.rs`). It exits when the scan ends and nothing elevated stays resident.
- Settings, history and index are in the per-user data folder (`%LOCALAPPDATA%\Fynder`). `FYNDER_DATA` moves that folder; it is the only portable option.

## Crates
| Crate | Holds |
|---|---|
| `search-core` | Pure logic: record and query types, the query parser (`parser.rs`), matching (`matcher.rs`), usage and ranking (`usage.rs`), text folding, kinds of files |
| `index-engine` | Per-volume partitions, scan and live update state (`engine.rs`, `state.rs`), search over them (`search.rs`), snapshot and persistence (`persist.rs`), rules for exclusions (`rules.rs`) |
| `windows-platform` | Win32 and Shell code: `fs/` (walk, watchers, volumes), `ntfs/` (MFT, USN journal, elevated helper, access gate), `shell/` (apps, actions, icons, previews, context menu), `input/` (hook, hotkey, tray, single instance, window helpers), `explorer/` (Explorer windows, dialogs, focus) |
| `launcher-core` | Settings schema and persistence, history, web keywords, custom commands, calculator, composition of launcher rows |
| `app` | Slint windows (`ui/`), controllers (`app.rs`, `core.rs`, `search.rs`, `overlay.rs`, `deep.rs`, `settings_ui.rs`, `widget.rs`), actions execution (`exec.rs`), preview queue (`preview.rs`) |
| `bench` | Synthetic index benchmark harness; results are git-ignored (`benchmarks/results`) |

## Index storage
- Decided at SF-01 (docs/DECISIONS.md): an own format, one immutable snapshot per volume (memory-mapped, folder pre-order) plus a small in-memory delta with tombstones. Compaction rewrites the snapshot in the background.
- The decision was taken without a recorded benchmark against SQLite or redb. Fynder itself is measured at 100 thousand, 1 million and 5 million items (docs/STATUS.md).
- Stable volume and file identity: file reference plus sequence, as the design says. Path reconstruction, hard links and parent renames are handled in the engine; the open cases are in docs/reviews (SF-19 M and low items).

## Closed folders
A developer's drive is mostly dependencies, build output and version control data. A closed folder is found, and what is in it is not indexed. `index-engine/src/smart.rs` holds the rules; the builder, the comparing scan, live changes, the walk and the watcher all ask it. The switch is `Exclusions::smart` (on by default); changing it rebuilds. So does another `smart::VERSION`, which is part of the hash of the rules: the old index stays searchable until the new one is ready.

- The full lists are `CLOSED_NAMES`, `SIBLINGS`, `marker` and `COMPILED_EXTS` in `smart.rs`; the ones below are the first of them, and [the site](../site/docs.html#skipped) lists them by language.
- **By name:** `node_modules`, `bower_components`, `.git`, `.svn`, `.hg`, `__pycache__`, `site-packages`, `.gradle`, `.dart_tool`, `.next`, `.nuxt`, `.tox`, `.nox`, `.mypy_cache`, `.pytest_cache`, `.ruff_cache`, `.pnpm-store`, `.parcel-cache`, `.terraform`, `.vs`, `.svelte-kit`, `.angular`, `.turbo`, `.vite`, `.expo`, `.yarn`, `.nyc_output`, `.sass-cache`, `.phpunit.cache`, `.hypothesis`, `.eggs`, `*.egg-info`, `__pypackages__`, `.ipynb_checkpoints`, `.cxx`, `.externalNativeBuild`, `CMakeFiles`, `.stack-work`, `dist-newstyle`, `.zig-cache`, `zig-cache`, `.bundle`, `.serverless`, `.aws-sam`, `.docusaurus`. Only names that a user does not give to a folder of their own.
- **By a file beside it:** `target` (`Cargo.toml`, `pom.xml`, `build.sbt`), `vendor` (`composer.json`, `go.mod`), `bin` and `obj` (`*.csproj`, `*.fsproj`, `*.vbproj`), `build` (`build.gradle`, `build.gradle.kts`, `CMakeLists.txt`, `pubspec.yaml`), `dist`, `out` and `coverage` (`package.json`; not `build`, which some projects write by hand), `build` and `dist` (`setup.py`, `setup.cfg`, `pyproject.toml`), `Debug`, `Release`, `x64` and `ipch` (`*.sln`, `*.vcxproj`; not `Win32` or `ARM64`, which often hold hand-written code), `Intermediate`, `Binaries` and `DerivedDataCache` (`*.uproject`), `_build` and `deps` (`mix.exs`), `_build` (`dune-project`, `rebar.config`).
- **By a file in it:** `pyvenv.cfg`, `CACHEDIR.TAG`, a `.php` file named with a hash of 32 or more hex digits (compiled templates).
- **Compiled files** are left out everywhere: `pyc pyo class rlib rmeta ilk tlog pch ipch gch beam o` and more. `obj`, `lib`, `pdb`, `bin`, `dat` and `map` stay, because they are also names of files that people make.
- **Program packages:** a folder with an `.exe` and at least 20 run-time files directly in it. In it and below it, run-time files (`dll pyd so dylib mui pak ocx drv cpl sys nls winmd pri cat manifest node`) are left out. Every folder and every other file stays. A sub folder is not closed, so that a document, picture or source file in it can not disappear.
- **Never:** a drive root, the root of an added folder, the folders in `high_priority` (priority folders, Desktop, Documents, Downloads) and the folders on the way to them. Rules apply again below them.

The index stores two record flags, `CLOSED` and `PACKAGE`, so that a change inside is refused by a look at its folder. The walk does not read a folder closed by name or by a file beside it. A folder closed by a file in it is listed once and its sub folders are not read.

Evidence that appears as a live change (a new `Cargo.toml` or `pyvenv.cfg`) closes at once. Evidence that goes, and a folder that becomes a package, are noticed by the next full check; opening a folder again or ending a package can take two checks. A drive with a change journal is checked only when the journal loses changes, or at a rebuild. A compaction keeps the flags.

## Access model
- A normal scan and the first index run with the user's own rights.
- The turbo helper reads everything on the volume. Its stream passes through this process, so the access gate (`ntfs/gate.rs`) marks every folder this user cannot list (`flags::UNLISTED`). The builder then drops everything below such a folder (`index-engine/src/builder.rs`). Names the user may not list never reach the index.
- Results are not checked against access rights when they are shown. Action time checks only that the item is still a file or folder (`windows-platform/src/shell/actions.rs`). See docs/SECURITY.md.

## Threads, cancellation and idle work
- Design rule: the UI thread does not wait for the index. Work goes through channels and cancellation tokens. Known exception: `rebuild_all` runs on the UI thread (SF-19, low).
- Idle work: each walked volume and each journal volume wakes every 100 ms or 200 ms even when nothing happens (SF-19 M8, open). The target is no idle spinning (docs/QUALITY.md: idle CPU at or below 0.5 %). This is not yet measured.
- Rescans: a command sent during a rescan can cancel it without a restart (SF-19 H3, open).

## Renderer and UI toolkit
- Slint with the software renderer (DECISIONS). No GPU context.
- Windows are described in docs/UI.md.

## Dependencies and licence
- Rust workspace; `windows` crate for Win32, Slint for UI, serde for settings and the parser's custom filters.
- Slint is GPLv3 or commercial; royalty-free use needs attribution in the About page (shown). The owner picks the final licence before public release (DECISIONS). Our own code is MIT by default (DECISIONS).
- Build outputs go to the shared Rust root when scripts set it (`scripts/env.ps1`, `scripts/env.sh`).

## Targets, not yet met
Warm activation, search latency, first results time, memory and idle CPU in docs/QUALITY.md are targets. None is measured on the full index.
