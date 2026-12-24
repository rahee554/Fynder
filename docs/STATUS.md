<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Status

Updated at commit 96756b7 (branch `sf-13-integration`). Not a release.

## Where things stand
- The app runs as a preview. Its launcher, typing, highlights, arrow keys, action panel and calculator were seen working on Windows 11 (build 26300) at a5ae8e7, on a hidden desktop, with a 105-item sample index.
- Integration (SF-13) is in progress. The deep search window and settings window were merged after a5ae8e7 and have not been run.
- Tests for the tree after a5ae8e7 have not been run, except the per-commit runs listed below.
- No task is Verified (see docs/TASKS.md).
- Open correctness findings from the SF-19 review are still in the code: double Ctrl in deep search can hide the launcher and keep the keyboard (H2), a rescan is lost when a command arrives during it (H3), the widget and launcher keyboard hand-over (M2), and idle wakeups every 100 ms or 200 ms per volume (M8). Some other findings were committed as fixes in 59fd4b6 and later (see docs/reviews/ and docs/SECURITY.md); those fixes are not re-reviewed.

## Not measured yet
- Idle and running memory and CPU with all drives indexed.
- Turbo scan (elevated) on a real drive.
- Frame times of the windows (docs/UI.md).
- Benchmarks at 100k, 1M and 5M records (docs/QUALITY.md targets). The harness exists (`crates/bench`), no results are committed.
- Any Windows run of the installer (docs/PACKAGING.md checklist not run).

## Evidence log
Only the runs listed here are evidence. "Not run" means it has not been run on the stated tree.

| Commit | Command or action | Host | Result | Scope and limits |
|---|---|---|---|---|
| a5ae8e7 | `cargo test --workspace` | not recorded in this file | 254 passed, 0 failed, 18 ignored | Whole workspace at that commit |
| 81da7a7 | `cargo test -p windows-platform` (SF-16a) | not recorded | 119 passed | windows-platform only |
| 4b2c8e5 | `cargo test` for index-engine, launcher-core, windows-platform (SF-16b) | not recorded | index-engine 17 passed; launcher-core 89 passed; windows-platform 124 passed, 17 ignored | Three crates only |
| a5ae8e7 | Preview build run | Windows 11 build 26300, hidden desktop | Launcher, typing, highlights, arrow keys, action panel and calculator worked | Sample index of 105 items |
| a5ae8e7 | Idle and in-use memory of the preview | Windows 11 build 26300 | Idle private working set 1.4 to 1.7 MB; 9.2 MB in use | 105-item sample index. Not representative of real drives |
| a5ae8e7 | Walker only, first scan of real C: without admin | not recorded (Windows) | 4.57 million entries: 50.6 s and 23.5 s in two runs | Walker only, not the full indexer; no admin |
| a5ae8e7 | Temporary tests from the SF-19 review, `cargo test -p index-engine sf19` | not recorded | 2 passed; reproduced M4 (duplicate row) and H3 (scan state after resume) | Temporary tests, removed afterwards |
| 96756b7 | This documentation change | none | Not compiled (the disk is busy) | Docs only |

Not run on the current tree: formatting, clippy, workspace tests, release build, parser and ACL tests, Windows VM smoke test, install and uninstall, restart recovery, UI keyboard and DPI checks, security re-review.

## Open findings (from reviews, status by reading the code at 96756b7)
| Finding | Source | Status |
|---|---|---|
| H2 double Ctrl in deep search hides the launcher and keeps the keyboard | SF-19 | Open in code (`double_ctrl_again_deep` default true) |
| H3 rescan lost when a command arrives during it | SF-19 | Open (no `scan_due` in `index-engine/src/engine.rs`) |
| H1 Alt+F4 hides the launcher for good | SF-19 | Fix present (`on_close_requested` in `app/src/app.rs`); not re-reviewed |
| M1 widget loses first character | SF-19 | Fix claimed in 59fd4b6; not re-reviewed |
| M2 hidden window keeps the keyboard | SF-19 | Open or partly fixed; not checked |
| M3 late result steals focus | SF-19 | Not checked |
| M4 fuzzy pass returns same file twice | SF-19 | `dedupe` parameter exists in `index-engine/src/search.rs`; not re-tested |
| M5 offline extra folder loses its index | SF-19 | Fix claimed in 59fd4b6; not re-reviewed |
| M6 one preview thread per arrow key | SF-19 | Fix claimed in 59fd4b6; not re-reviewed |
| M7 Enter before rows is dropped | SF-19 | Fix claimed in 59fd4b6; not re-reviewed |
| M8 idle wakeups every 100 ms or 200 ms per volume | SF-19 | Open (`fs/watch.rs` SLICE = 100 ms) |
| SF-16 H1 icon fetch from a remote share | SF-16 | Fix in 81da7a7 ("no remote icon reads"); not re-reviewed |
| SF-16 M1 to M5, L1 to L11 | SF-16 | See docs/SECURITY.md; only the fixes named in commit messages are listed there |

## Build baseline
Not run in this documentation task. The baseline commands are in docs/QUALITY.md. Record the next run here with the commit, host, command and exit code.
