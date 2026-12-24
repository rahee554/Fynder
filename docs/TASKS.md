<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="28"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Task ledger
Updated at commit 96756b7 (branch `sf-13-integration`). Facts only; each state is backed by the evidence column.

States:
- **Planned**: no commit for the task.
- **In progress**: commits exist, but work is still open (WIP, open review findings, or no final review).
- **Merged**: committed and merged into the integration branch, with targeted tests that passed at that commit. Files only (no test) is said in the evidence column.
- **Verified**: reviewed on a real Windows run. No task is Verified yet. The preview build at a5ae8e7 was run on Windows, but no review was recorded for it, so it does not count.

Dependencies refer to integration readiness, not permission to start against agreed mocks.

| ID | Task | Owner | Dependencies | State | Commits |
|---|---|---|---|---|---|
| SF-01 | Contracts and workspace | coordinator | none | Merged | 94c7e6d, ff99265 |
| SF-02 | Query parser and scope routing | search-parser | 01 | Merged | 84a9ef0, 2284a11 (merge) |
| SF-03 | Ranking and hot cache | ranking | 01 | Merged | 1143756, 448fa65 (merge) |
| SF-04 | Partition storage and snapshots | storage | 01 | Merged | efc8608, 8f2d6d9, 67924d7 |
| SF-05 | NTFS and USN ingestion | ntfs | 01 | Merged | 3f80ed4, 6e7d55f, 0b702aa (merge), 4fe3ac0 (merge) |
| SF-06 | Fallback roots/network/watchers | filesystem | 01 | Merged | f443fa3, 11f346e (merge) |
| SF-07 | Launcher design and tokens | ui-designer | none | In progress | 4952f8b, 088ac19, dcb3f10, ff4a804, d402e05, 034eefe (merge WIP 4) |
| SF-08 | Slint launcher and deep search | ui-builder | 01,07 | In progress | a5ae8e7, ea8d95d, 82878fb (merge) |
| SF-09 | Hotkey, tray, singleton, widget | windows-shell | 01 | Merged | f95ac9e, 5926e33 (merge) |
| SF-10 | Explorer and Quick Switch | explorer | 01 | Merged | ce4a83d, bd3aa01 (merge) |
| SF-11 | Apps, actions, preview | actions | 01 | Merged | 9970829, db8dfbf (merge) |
| SF-12 | Settings, history, privacy | settings | 01 | Merged | 223e4ff, cda8d15 (merge) |
| SF-13 | Integration vertical slice | integrator | 02-12 | In progress | 1d3277e, f8c6336, a5ae8e7 (integration), e24c0f3 and f3f9327 (merges) |
| SF-14 | Fixtures and property tests | test-writer | 01 | Planned | none tagged; tests sit inside SF-02 and SF-04 commits |
| SF-15 | Performance benchmarks | benchmark | 01 | Merged | 4af126b, c9ab7f6 (merge) |
| SF-16 | Security review and fixes | security-reviewer | 13 | In progress | b43e9e5 (review), 81da7a7, 0b0e10c, 4b2c8e5, 2f6e5d0, 96756b7 |
| SF-17 | UX and parity review | ui-designer | 13 | Planned | none |
| SF-18 | Windows packaging and smoke | packaging | 13 | Merged | 56adf8d, 5501937, d749523 (merge), 78f7e09, 663062f, 55daa15 (merge) |
| SF-19 | Final critique and release gates | coordinator | 14-18 | In progress | correctness review at a5ae8e7 (see below) |
| SF-20 | Brand, logo, landing page (not in the original plan) | ui-designer | none | Merged | c0d439b, 9452cc8, fd0a124, 75b41e3 (merge), 9c84e85, 20523ab (merge) |
| SF-21 | Open-source project files and CI (not in the original plan) | coordinator | none | Merged | 93fd60f, 9802646 (merge) |

## Evidence per task
Tests: the workspace run at a5ae8e7 (254 passed, 0 failed, 18 ignored) covers every crate as it was at that commit. Per-commit runs are listed in docs/STATUS.md. No test run exists for the tree after a5ae8e7 except the SF-16 runs at 81da7a7 and 4b2c8e5.

| ID | Evidence | Reviewer | Remaining blockers |
|---|---|---|---|
| SF-01 | Covered by the workspace run at a5ae8e7 | none recorded | none known |
| SF-02 | Parser unit tests in `search-core/src/parser.rs`; part of the a5ae8e7 workspace run | none recorded | Not checked on Windows beyond the preview's typed queries |
| SF-03 | Matcher and ranking tests; part of the a5ae8e7 run | none recorded | Hot cache is not in the code read for SF-19 (see SEARCH.md) |
| SF-04 | index-engine 17 passed at 4b2c8e5 | none recorded | Idle memory with all drives not measured |
| SF-05 | Code merged; the turbo scan (elevated MFT read) has not been run with real elevation. The walker timings are under SF-06 | security review round 1 (b43e9e5), no re-review | Turbo scan with real elevation not measured; SF-16 M4 not re-reviewed |
| SF-06 | Walker only, real C: without admin: 4.57 million entries, 50.6 s and 23.5 s in two runs (not part of a test) | none recorded | SF-19 M8 open: 100 ms wait slices on every volume (`fs/watch.rs:40`) |
| SF-07 | Renders and screenshots at d402e05; mock data | none recorded | Final UX review (SF-17); screen reader, IME, touch not run |
| SF-08 | Preview build a5ae8e7 on Windows 11 build 26300, hidden desktop: launcher, typing, highlights, arrow keys, action panel, calculator worked | SF-19 correctness review (read only) | SF-19 H2 open (double Ctrl again in deep search); H3 open; M3 partly; fixes of 59fd4b6 not re-reviewed |
| SF-09 | State machine tests in `input/state.rs`; no Windows run recorded for the tray or hooks | none recorded | SF-19 H1 (Alt+F4) and M2 claimed fixed in 59fd4b6, not re-reviewed; double Ctrl open case H2 |
| SF-10 | No Windows run recorded for Explorer type-to-search or Quick Switch | none recorded | Compatibility matrix not written; no run on real dialogs |
| SF-11 | Unit tests in the shell modules; SF-16a icon and quoting fixes in 81da7a7 | security review (b43e9e5) | SF-16 H1 fix not re-reviewed; preview of images runs in-process (SF-16 L8) |
| SF-12 | launcher-core 89 passed at 4b2c8e5 | security review (b43e9e5) | SF-16 L10 (history files left behind) fixed by 4b2c8e5 per commit message; not re-reviewed |
| SF-13 | Workspace 254 passed at a5ae8e7; preview run at a5ae8e7 (see SF-08). Tests after a5ae8e7 not run | SF-19 correctness review (read only, plus temp tests) | Tests of the merged tree after a5ae8e7 not run; SF-19 H2, H3, M2, M8 open; deep search and settings windows merged after the review |
| SF-14 | None | none | No dedicated fixtures or property test task was run |
| SF-15 | Harness exists; raw results are git-ignored and none are committed | none | No benchmark run recorded in the repo |
| SF-16 | windows-platform 119 passed at 81da7a7; windows-platform 124 passed and index-engine 17 and launcher-core 89 at 4b2c8e5 | security review round 1 (b43e9e5) | No round 2 review; several Low findings have no fix commit (see SECURITY.md) |
| SF-17 | None | none | Not started |
| SF-18 | Packaging script and installer files exist; not built, installed or run here | none | VM checklist "not yet run" (docs/PACKAGING.md); no code signing |
| SF-19 | Read-only review file `docs/reviews/SF-19-correctness.md` (in worktree agent-a77018f239d2a8fde, not on this branch); 2 temp tests passed at a5ae8e7 | this review | H2, H3, M2, M8 still in code (checked by reading); final release gates not run |
| SF-20 | Brand files and landing page; no test | none | none recorded |
| SF-21 | Project files and CI workflow files; CI not run here | none | none recorded |

## Release gates (from INITIATE.md and WORKFLOW.md) not yet passed
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo build --release`: not run on the current tree.
- `cargo test --workspace` on the current tree: not run.
- Windows VM smoke, install/uninstall, restart recovery, UI keyboard/DPI: not run.
- Security re-review of round 1 fixes: not done.
- Benchmarks at the target sizes (100k, 1M, 5M records): not run.

## File ownership
| Task | Owned paths |
|---|---|
| SF-01 | `Cargo.toml`, all `crates/*/Cargo.toml`, `search-core/src/{types,query,cancel,text,kinds}.rs`, `index-engine/src/provider.rs`, `windows-platform/src/{lib,events}.rs` |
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
