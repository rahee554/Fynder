# Contributing to Fynder

Thank you for helping. Fynder is pre-release. The task list in [docs/TASKS.md](docs/TASKS.md) shows what is planned and what is done.

## Set up

1. Install Windows 10 22H2 or Windows 11 (x64), Git, Rust stable with the MSVC target, and Visual Studio Build Tools with the "Desktop development with C++" workload.
2. Clone the repository and run the checks below.
3. Optional: on a machine with a shared Rust build root, dot-source `scripts/env.ps1` first. Without it, cargo uses its defaults.

## Crate map and where to start

| Crate | Start here if you want to |
|---|---|
| `search-core` | Work on the query parser, matching, ranking or usage history. Pure logic with no Windows dependency; a good place for tests. |
| `index-engine` | Work on index storage, snapshots and reconciliation. |
| `windows-platform` | Work on Win32, NTFS, Shell or input code. Keep unsafe code small and documented. |
| `launcher-core` | Work on settings, commands, web keywords and history. |
| `app` | Work on the Slint user interface. |
| `bench` | Add or improve benchmarks. |

The file ownership table in [docs/TASKS.md](docs/TASKS.md) shows which paths each task covers.

## Ground rules

- **Measure before optimising.** Attach numbers to any performance change. Targets are in [docs/QUALITY.md](docs/QUALITY.md).
- **No `unsafe` without a `// SAFETY:` comment** that states the invariant the block relies on.
- **No new dependency without a reason.** Say in the pull request why the standard library or an existing crate is not enough. Check the licence.
- **No network access** in the application or in tests.
- **No telemetry**, in any form.
- **Tests must not touch your desktop or your files.** Do not send input, show windows, install hooks, change the registry or clipboard, or start programs in an automated test. File system tests use a temporary folder under `std::env::temp_dir()`. Checks that need a real desktop go behind `#[ignore]` with a comment that says what to look for.
- **Keep it simple.** Few abstractions, no speculative options.

## Check commands

Run these before you open a pull request. CI runs the same checks on Windows.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

For a single crate, use `-p <crate>`, for example `cargo test -p search-core`.

## Commits and pull requests

- Write short commit messages in the imperative mood. If your change belongs to a task in `docs/TASKS.md`, start the message with the task ID, for example `SF-02: reject empty drive scope`.
- Keep a pull request to one purpose. Link the task or issue it relates to.
- Fill in the pull request template, including the checklist.
- If a change affects behaviour, performance or security, say how you checked it.
- Add an entry under `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md) for user-visible changes.

## Reporting performance problems

Use the performance issue form. Include:

- Hardware, Windows build, Rust version and Fynder version or commit.
- The dataset: number of files, drives, and whether they are local NTFS, removable or network.
- Steps to repeat the problem, and how many repetitions you ran.
- Timings as p50, p95 and p99 where you can, plus peak working set and CPU use.

Do not claim that a change is faster until it is measured on the same machine against a baseline. Raw benchmark output belongs under `benchmarks/results/`.

## Decisions

Design decisions are recorded in [docs/DECISIONS.md](docs/DECISIONS.md). Add a dated entry when you make or change a decision that others depend on. Do not rewrite an old entry; add a new one that supersedes it.

## Licence of contributions

By submitting a contribution, you agree that it is licensed under the MIT licence of this project.
