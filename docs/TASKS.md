<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Task ledger

Release 0.1.0 state on 2026-12-25. Facts only.

States (as defined here):
- **Planned**: no commit.
- **In progress**: commits exist, work or review findings are still open.
- **Merged**: committed and merged, with targeted tests passing at that commit (or, for installer and docs, the files exist and are built).
- **Verified**: reviewed, and the behaviour was run on a real Windows desktop.

Live run = hidden Windows 11 desktop (build 26300), release build of 9b8c972, 105-item sample index. Live test = `scripts/test-live.ps1` with real keys on GitHub Actions (SF-22). Not tested live: drag and drop, screen reader, IME, touch.

| ID | Task | Owner | State | Commits | Evidence | Remaining blockers |
|---|---|---|---|---|---|---|
| SF-01 | Contracts and workspace | coordinator | Merged | 94c7e6d, ff99265 | workspace tests (see STATUS) | none known |
| SF-02 | Query parser and scope routing | search-parser | Merged | 84a9ef0, 2284a11 | parser tests in workspace run | no Windows-specific scope checks (UNC, offline) |
| SF-03 | Ranking and hot cache | ranking | Merged | 1143756, 448fa65 | matcher and ranking tests | hot cache not in code (SEARCH.md) |
| SF-04 | Partition storage and snapshots | storage | Merged | efc8608, 8f2d6d9, 67924d7 | index-engine 42 passed at d2cc570; memory with real drives in STATUS | none known |
| SF-05 | NTFS and USN ingestion | ntfs | Merged | 3f80ed4, 6e7d55f, 0b702aa, 4fe3ac0 | code; SF-19 round 2 engine review | turbo scan with real elevation not run; SF-16b R1 accepted (DECISIONS) |
| SF-06 | Fallback roots, network, watchers | filesystem | Merged | f443fa3, 11f346e | walker timings (STATUS) | SF-16a/16b low items; offline folder not searchable after restart (SF-19 M5) |
| SF-07 | Launcher design and tokens | ui-designer | Merged | 4952f8b ... 034eefe, 5757358 | three critique rounds on renders; live run of the windows | screen reader, IME, touch not tested |
| SF-08 | Slint launcher and deep search | ui-builder | Verified | a5ae8e7, ea8d95d, 82878fb, 18fa02d, 14805d3 | live run at 9b8c972: launcher, arrow keys, settings (9 pages), Alt+F4 recovery, Ctrl+F deep search with results; SF-19 round 2 review | SF-19 round 2 N1, N5, N6 fix claimed in 18fa02d, not re-reviewed |
| SF-09 | Hotkey, tray, singleton, widget | windows-shell | Merged | f95ac9e, 5926e33, 92f8274, e574104 | live run: tray menu opens on the context-menu message, Esc closes, tray > Settings, second start shows launcher | widget not run live |
| SF-10 | Explorer and Quick Switch | explorer | Merged | ce4a83d, bd3aa01 | live test (SF-22) | Explorer tabs of Windows 11 not run |
| SF-11 | Apps, actions, preview | actions | Merged | 9970829, db8dfbf, 81da7a7 | SF-16a re-review and round 3 (no High or Medium open) | low findings open (SF-16a round 3) |
| SF-12 | Settings, history, privacy | settings | Merged | 223e4ff, cda8d15, 4b2c8e5 | launcher-core 89 passed at 4b2c8e5; settings window live run | none known |
| SF-13 | Integration vertical slice | integrator | Merged | 1d3277e, f8c6336, a5ae8e7, 14805d3, e6a47f5 | live run at 9b8c972; SF-19 round 2 review | a38b67c was noted as not compiling after its merge (fixed by 0e39a9c, not checked) |
| SF-14 | Fixtures and property tests | test-writer | Planned | none tagged | tests sit in SF-02 and SF-04 commits | no dedicated task output |
| SF-15 | Performance benchmarks | benchmark | Merged | 4af126b, c9ab7f6 | three runs at 100k, 1M and 5M on GitHub, all targets for searches met; real drives measured (STATUS) | time until a window is drawn not measured |
| SF-16 | Security review and fixes | security-reviewer | In progress | b43e9e5, 81da7a7, 0b0e10c, 4b2c8e5, 2f6e5d0, 96756b7, e574104, 92f8274 | rounds 1 to 3 (docs/reviews); no High, critical or Medium open per SF-16a round 3 | fixes of the last low findings not looked at by a reviewer; R1 accepted (DECISIONS) |
| SF-17 | UX and parity review | ui-designer | In progress | inside SF-07 critique, live run | live run | screen reader, IME, touch not tested |
| SF-17a | Lean index: build in pieces, compare instead of rebuild | storage | Merged | ecafd81, d2cc570, 867719f | reviewed twice, no lost entries; index-engine 42 passed; measurements in STATUS | one low finding accepted (DECISIONS) |
| SF-17b | One scan per physical disk, quiet checks | filesystem | Merged | 54497fc | reviewed; windows-platform 159 passed, 19 ignored | first scan of a slow hard disk takes long; the turbo scan is the fast way |
| SF-18 | Windows packaging and smoke | packaging | Merged | 56adf8d, 5501937, d749523, 78f7e09, 663062f, 55daa15, b3d9d88, 026e3f4, f0d0f93 | installed, started, upgraded and removed on GitHub Actions at f0d0f93; security review with no blocker left | not tried on a personal PC or as a standard user; no code signing |
| SF-19 | Final critique and release gates | coordinator | Merged | review rounds 1 to 3 (docs/reviews), fixes 846216b, c668ffc, 807ff09 | round 3: 0.1.0 may be released; its medium finding and seven of ten low ones are fixed | L3, L9, L10 (STATUS); the last fixes were not looked at by a second reviewer |
| SF-20 | Brand, logo, landing page | ui-designer | Merged | c0d439b, 9452cc8, fd0a124, f329f26 | files only | owner chose the folder-with-lens logo (f329f26) |
| SF-21 | Open-source project files and CI | coordinator | Merged | 93fd60f, 9802646 | CI and Release workflows run on GitHub | none recorded |
| SF-22 | Live test with real keys and clicks | windows-shell | Merged | ac7b025, f22ae25, 1ff25da, f3dfea2, 39185f5, 403bbbe, a2a82a0, 09d36e6 | five groups, all passed on GitHub (STATUS). It found and fixed: double Ctrl did nothing in Fynder's own windows, a slow Explorer got a second window, Show in folder did not select the file | runs on Windows Server 2025 only |
| SF-23 | Texts of README and website | docs-writer | Merged | 7a9d125, fae028d, a8517e4 | pictures looked at | none known |
| SF-24 | Pinyin (after 0.1.0) | ranking | Merged | ee5cf29 | unit tests; search cost for Latin names 3 to 9 % higher in a benchmark; live test (SF-27) | none known |
| SF-25 | Folder favorites and quick drive selection (after 0.1.0) | ui-designer | Merged | 8b5aa9e, 7af2b53, d6cd4ae, 1896be4, 0ff420c | two reviews, findings fixed; pictures and key checks (`render_ui`), unit tests; live test (SF-27) | recent folders in Places and locked, offline and removable drives not run live |
| SF-26 | Editor for search filters (after 0.1.0) | settings | Merged | 7b88a08, 21130e4, 49d4fae, cbce84b | pictures looked at, unit tests; filters from the settings file in the live test (SF-27) | editor not run live |
| SF-27 | Live test of Places, favorites, Pinyin and filters (after 0.1.0) | windows-shell | Merged | 06f5e5f | 32 checks passed on GitHub, and the five older groups again ([run](https://github.com/rahee554/Fynder/actions/runs/51680252855)) | the save dialog and the old open dialog with Places |
| SF-28 | Review of Pinyin and the filter editor (after 0.1.0) | critique | Merged | 829102a, f284231 | two rounds. Fixed: two searches at a new snapshot could wait for each other for good (not in 0.1.0), filters of one letter, small faults of the editor and the filter buttons | none; `bj qrep` stays a documented limit (SEARCH) |
| SF-29 | Automatic updates (0.2.0) | coordinator | Merged | 4faa2a6, b881b2f, 3941889, 3565946, eed0505, 487f274, f8ed681, a7cde86, 09c3ed4 | contract in UPDATE.md; real updates of an installed, an all-users and a portable copy on GitHub, and the installer test with the upgrade from 0.1.0 (STATUS) | the administrator question, a standard user, Windows 10 and 11 not run |
| SF-30 | Security review of the updater | security-reviewer | Merged | 09c3ed4 | two rounds ([review](reviews/SF-30-updater.md)): one high and four medium findings, all fixed | three low findings accepted |
| SF-31 | Ranking, drives, folder actions, similar names, name map, partial results (0.3.0) | coordinator | Merged | 4473b40 | 489 unit tests, clippy and picture checks passed on 2026-12-26; searches on a copy of a real index of 2.9 million items (STATUS) | run live on a hidden desktop (STATUS); opening VS Code and a new Explorer window not tried |
| SF-32 | C: off by default, personal folders, folders the user opens (0.3.0) | settings | Merged | 4473b40 | unit tests; Indexing page looked at | Indexing page and personal folders seen in the live run (STATUS); the visited folders were not run live |
| SF-33 | Web changelog (0.3.0) | docs-writer | Merged | 4473b40 | links, anchors and nesting checked by script | |
| SF-34 | About page, date filter of deep search (0.3.0) | ui-builder | Merged | 4473b40 | pictures and key checks | links not opened, screen reader not tried |
| SF-35 | Closed folders and program packages (0.3.0) | storage | Merged | 4473b40 | unit tests with 150 random drives | saving on a real drive not measured; no journal or turbo scan run |
| SF-36 | Hidden folders by name only (0.3.0) | coordinator | Merged | 4473b40 | unit tests, real index copy, live run (STATUS) | |
| SF-37 | Review of SF-31 to SF-36 | critique | Merged | 4473b40 | seven findings, all fixed; three have a test of their own | second review 2026-12-26: nine findings (real match shown as similar, remount when a folder is listed in two letter cases, hidden results blocked by abbreviations or by Tab, lock held during a search, `hidden:` with ordinary folders, leftover index of visited folders, removal by position), all fixed; 492 tests passed, 0 failed, clippy clean. smart.rs, rules.rs and the walk and watch changes were not read in it |
| SF-38 | Selecting in every list, copy and move to a folder, tags, dragging out, update message, Shift+Enter (0.4.0) | coordinator | Merged | 5dbb305 | 500 tests passed, 0 failed, 21 ignored; clippy clean; key and mouse checks of the windows; live run on a hidden desktop (STATUS); review with ten findings, all fixed | not run live: a drag with a real mouse, "Move to", "Choose a folder", the scripts `test-live.ps1` and `test-update.ps1` |
| SF-39 | Rename several, undo, basket, export, ticks taken along to deep search, remembered window, message about taken shortcuts (0.5.1) | coordinator | Merged | 069ec55 | 517 tests passed, 0 failed, 21 ignored; clippy clean; key checks of the windows; live run on a hidden desktop (STATUS); review with nine findings, then a second one with two, all fixed | not run live: saving an export, undoing a copy, several monitors. Accepted: a move of a folder to another drive that is cancelled half way is not offered for undo |
| SF-40 | Checkboxes on demand, small action menu, keys while Ctrl is held, hidden items with Ctrl+H, bring files to a folder, icons in the bar, Liquid Glass, faster first results, index check after an update, nothing from drives that are off (0.5.1) | coordinator, glass by an agent | Merged | 069ec55 | 529 tests passed, 0 failed, 22 ignored; clippy clean; key checks of the windows; independent review with six findings and five nits, all fixed (the eye for hidden items and the longer language list came after it); live run on a hidden desktop (STATUS) | not run live: moving with "Bring files here", glass on a real desktop, a hung Explorer |
| SF-41 | More build folders and compiled files left out of the index (0.5.1) | agent | Merged | 069ec55 | tests of index-engine and windows-platform; indexes of 0.4.0 (copies) were built again and stayed searchable | a file in Downloads that is called `.o` or `.class` is not found any more |
| SF-42 | Plainer website, shorter docs with pictures (0.5.1) | coordinator | Merged | 069ec55 | links and anchors checked; no overflow or broken picture on 8 pages at 375, 768 and 1280 px; light and dark looked at; render_ui, clippy and 529 tests passed | GitHub Pages serves it; not looked at there in a browser |
| SF-43 | Open and save dialogs: the file is marked and its name filled in (0.5.5) | coordinator | Merged | 6a081ae | 573 tests passed, 0 failed, 23 ignored; clippy clean; live test with a real Open dialog and 400 files on a hidden desktop: marked after 0.1 to 0.3 s | not run on a real desktop or with old dialogs; Open is never pressed |
| SF-44 | Actions of the open folder with arrow up and with Ctrl and twice Shift; choice of the actions in the menu (0.5.5) | agent, merged by coordinator | Merged | 6a081ae | tests as SF-43; key checks of the windows | Ctrl and twice Shift not run with real keys |
| SF-45 | Tidy up: duplicates, empty folders, large and old files; chart of a folder; baskets with names; bringing files to a folder; numbers on the filter buttons (0.5.5) | coordinator | Merged | 6a081ae | tests as SF-43; two independent reviews, all findings fixed; live run on a hidden desktop (STATUS) | deleting duplicates to the Recycle Bin not run live |
| SF-46 | Search inside a folder by its name, why a file is not found, F5 reads a folder again (0.5.5) | coordinator | Merged | 6a081ae | tests as SF-43, among them random indexes against a model; live run (STATUS) | |
| SF-47 | Own title bar, live glass in the big windows, hidden items marked, move or copy by dragging (0.5.5) | coordinator, title bar by an agent | Merged | 6a081ae | tests as SF-43; hit tests and contrast of the glass measured in a real window (at least 4.6) | not run live: a drag with a real mouse, a maximized window beside a taskbar that hides |
| SF-48 | The copy that is started takes over from one in another folder (0.5.6) | coordinator | Merged | a6f0a4a | 574 tests passed, 0 failed, 23 ignored; clippy clean; live run with two copies (STATUS) | not run live: taking over while files are copied |
| SF-49 | Icon and name in the top row of deep search (0.5.6) | coordinator | Merged | a6f0a4a | 576 tests passed, 0 failed, 23 ignored; clippy clean; pictures of all widths looked at | |
| SF-50 | "Find duplicates" as a button and Alt+D, empty files in "Tidy up" (0.5.6) | coordinator | Merged | a6f0a4a | tests as SF-49; live run on a hidden desktop (STATUS) | moving them to the Recycle Bin not run live |
| SF-51 | Delete permanently with Shift, empty files and folders in one list, progress and result of deleting (0.5.7) | coordinator | Not committed | working tree on 50e5f65 | 584 tests passed, 0 failed, 24 ignored; clippy clean; key checks of the windows; live run on a hidden desktop (STATUS) | no independent review. Not run live: an item without a Recycle Bin, "Stop" |
| SF-52 | Deep search in one folder; its duplicates, also with files elsewhere (0.5.7) | coordinator | Not committed | working tree on 50e5f65 | tests as SF-51; live run (STATUS) | not run live: "Choose a folder", choosing a folder in the menu "In" |
| SF-53 | Release files with the version in their name; the old names stay for the updater (0.5.7) | coordinator | Not committed | working tree on 50e5f65 | `scripts/package.ps1` made setup (8.26 MB) and zip (8.59 MB) under both names, checksums match; the setup was not run here | the step of `pages.yml` that puts the new names into the website runs for the first time with this release |

## Release 0.1.0 gates
- Tests, clippy, formatting: passed on GitHub Actions at 0109fda (whole workspace); 341 passed, 0 failed, 20 ignored in the last local run. The Release workflow repeated them on the tagged commit, all passed.
- Real drives: 8 to 21 MB in the tray and 27 MB in deep search with 7.4 million items (STATUS).
- Installer: built, tested and published by the Release workflow from the tagged commit 4096064 (STATUS).
- Security: no critical, high or medium finding open in the program or in setup. Since 2026-12-25 a GitHub rule lets only accounts that may bypass it create, move or delete a `v*` tag.
- Keyboard, Explorer, dialogs and tray: live test passed on GitHub Actions at 21533d9 (STATUS).
- Not done: installer as a standard user and on a personal PC, turbo scan with a real administrator prompt, screen reader and IME tests, code signing.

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
