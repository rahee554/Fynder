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
