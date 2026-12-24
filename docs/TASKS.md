<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Task ledger

Release 0.1.0 state at 1c0d032. Facts only.

States (as defined here):
- **Planned**: no commit.
- **In progress**: commits exist, work or review findings are still open.
- **Merged**: committed and merged, with targeted tests passing at that commit (or, for installer and docs, the files exist and are built).
- **Verified**: reviewed, and the behaviour was run on a real Windows desktop.

Live run = hidden Windows 11 desktop (build 26300), release build of 9b8c972, 105-item sample index. Not tested live: Explorer type-to-search, Quick Switch in real dialogs, double Ctrl, drag and drop, screen reader, IME, touch.

| ID | Task | Owner | State | Commits | Evidence | Remaining blockers |
|---|---|---|---|---|---|---|
| SF-01 | Contracts and workspace | coordinator | Merged | 94c7e6d, ff99265 | workspace tests (see STATUS) | none known |
| SF-02 | Query parser and scope routing | search-parser | Merged | 84a9ef0, 2284a11 | parser tests in workspace run | no Windows-specific scope checks (UNC, offline) |
| SF-03 | Ranking and hot cache | ranking | Merged | 1143756, 448fa65 | matcher and ranking tests | hot cache not in code (SEARCH.md) |
| SF-04 | Partition storage and snapshots | storage | Merged | efc8608, 8f2d6d9, 67924d7 | index-engine 17 passed at 4b2c8e5 | idle memory with all drives not measured |
| SF-05 | NTFS and USN ingestion | ntfs | Merged | 3f80ed4, 6e7d55f, 0b702aa, 4fe3ac0 | code; SF-19 round 2 engine review | turbo scan with real elevation not run; SF-16b R1 accepted (DECISIONS) |
| SF-06 | Fallback roots, network, watchers | filesystem | Merged | f443fa3, 11f346e | walker timings (STATUS) | SF-16a/16b low items; offline folder not searchable after restart (SF-19 M5) |
| SF-07 | Launcher design and tokens | ui-designer | Merged | 4952f8b ... 034eefe, 5757358 | three critique rounds on renders; live run of the windows | screen reader, IME, touch not tested |
| SF-08 | Slint launcher and deep search | ui-builder | Verified | a5ae8e7, ea8d95d, 82878fb, 18fa02d, 14805d3 | live run at 9b8c972: launcher, arrow keys, settings (9 pages), Alt+F4 recovery, Ctrl+F deep search with results; SF-19 round 2 review | SF-19 round 2 N1, N5, N6 fix claimed in 18fa02d, not re-reviewed |
| SF-09 | Hotkey, tray, singleton, widget | windows-shell | Merged | f95ac9e, 5926e33, 92f8274, e574104 | live run: tray menu opens on the context-menu message, Esc closes, tray > Settings, second start shows launcher | double Ctrl not run live; widget not run live |
| SF-10 | Explorer and Quick Switch | explorer | Merged | ce4a83d, bd3aa01 | none live | type-to-search and Quick Switch not run on Windows |
| SF-11 | Apps, actions, preview | actions | Merged | 9970829, db8dfbf, 81da7a7 | SF-16a re-review and round 3 (no High or Medium open) | low findings open (SF-16a round 3) |
| SF-12 | Settings, history, privacy | settings | Merged | 223e4ff, cda8d15, 4b2c8e5 | launcher-core 89 passed at 4b2c8e5; settings window live run | none known |
| SF-13 | Integration vertical slice | integrator | Merged | 1d3277e, f8c6336, a5ae8e7, 14805d3, e6a47f5 | live run at 9b8c972; SF-19 round 2 review | Explorer and dialog paths not run live; a38b67c was noted as not compiling after its merge (fixed by 0e39a9c, not checked) |
| SF-14 | Fixtures and property tests | test-writer | Planned | none tagged | tests sit in SF-02 and SF-04 commits | no dedicated task output |
| SF-15 | Performance benchmarks | benchmark | Merged | 4af126b, c9ab7f6 | harness; real drives measured, see STATUS | targets at 100k, 1M, 5M not run |
| SF-16 | Security review and fixes | security-reviewer | In progress | b43e9e5, 81da7a7, 0b0e10c, 4b2c8e5, 2f6e5d0, 96756b7, e574104, 92f8274 | rounds 1 to 3 (docs/reviews); no High, critical or Medium open per SF-16a round 3 | fixes of the last low findings not looked at by a reviewer; R1 accepted (DECISIONS) |
| SF-17 | UX and parity review | ui-designer | In progress | inside SF-07 critique, live run | live run | screen reader, IME, touch not tested |
| SF-17a | Lean index: build in pieces, compare instead of rebuild | storage | In progress | none yet | measurements in STATUS | not merged |
| SF-17b | One scan per physical disk, quiet checks | filesystem | In progress | none yet | none yet | not merged |
| SF-18 | Windows packaging and smoke | packaging | Merged | 56adf8d, 5501937, d749523, 78f7e09, 663062f, 55daa15 | installer built by `scripts/package.ps1` at a32620d | VM checklist in docs/PACKAGING.md not run; no code signing |
| SF-19 | Final critique and release gates | coordinator | In progress | review rounds 1 and 2 (docs/reviews) | round 2: no open H or M in the code at 14805d3, except as listed in SF-08 | round 2 N1 (medium) and N2 to N7 (low) fixed in 9c1e6fa and 18fa02d, not looked at by a reviewer |
| SF-20 | Brand, logo, landing page | ui-designer | Merged | c0d439b, 9452cc8, fd0a124, f329f26 | files only | owner chose the folder-with-lens logo (f329f26) |
| SF-21 | Open-source project files and CI | coordinator | Merged | 93fd60f, 9802646 | files only; CI not run here | none recorded |

## Release 0.1.0 gates
- Tests: 323 passed, 0 failed, 18 ignored (whole workspace, a32620d). To be repeated on the released commit.
- Clippy: clean for fynder and windows-platform at 1c0d032. Whole workspace to be repeated on the released commit.
- Real drives: release build of a32620d with 8 real volumes, 5.5 million items, on a busy machine: start with a saved index ready after about 6 s, peak private memory 72 MB; in the tray 27 to 33 MB private working set; after a deep search 49 MB; index files 476 MB. First full index: peak 824 MB private, being reduced (SF-17a).
- Installer: built at a32620d, to be rebuilt from the released commit.
- Not done: VM checklist (install, upgrade, uninstall as standard user), screen reader and IME tests, code signing.

## File ownership
| Task | Owned paths |
|---|---|
| SF-01 | `Cargo.toml`, `crates/*/Cargo.toml`, `search-core/src/{types,query,cancel,text,kinds}.rs`, `index-engine/src/provider.rs`, `windows-platform/src/{lib,events}.rs` |
| SF-02 | `search-core/src/parser.rs` |
| SF-03 | `search-core/src/{matcher,usage}.rs` |
| SF-04 | `index-engine/src/*` except `provider.rs` |
| SF-05 | `windows-platform/src/ntfs/*` |
| SF-06 | `windows-platform/src/fs/*` |
| SF-07, SF-08 | `app/ui/*`, `app/examples/*` |
| SF-09 | `windows-platform/src/input/*` |
| SF-10 | `windows-platform/src/explorer/*` |
| SF-11 | `windows-platform/src/shell/*` |
| SF-12 | `launcher-core/src/*` |
| SF-13 | `app/src/*` |
| SF-15 | `bench/src/*`, `benchmarks/*` |
| SF-18 | `installer/*`, `scripts/*` |
