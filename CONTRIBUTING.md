<p>
  <a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg"><img src="assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Project](README.md) · [Documentation](docs/README.md)

# Contributing to Fynder

Thank you for helping. Fynder is at version 0.2, a public preview. The task list in [docs/TASKS.md](docs/TASKS.md) shows what is planned and what is done.

## Set up

1. Install Windows 10 (1809 or later) or Windows 11 (x64), Git, Rust 1.93 or newer with the MSVC toolchain, and the Visual Studio Build Tools with the "Desktop development with C++" workload.
2. Clone the repository and start the program:

   ```sh
   git clone https://github.com/rahee554/Fynder.git
   cd Fynder
   cargo run -p fynder
   ```

   If a Fynder is installed and running, it quits and yours goes on with its index, settings and history, so nothing is indexed again. Start the installed one again when you are done.

3. Quit your build from its tray icon before you build again. Windows does not overwrite a running program. `scripts/debug.ps1` does both: it quits the last build, builds and starts the new one.

To try things without touching your own index and history, set `FYNDER_DATA` to an empty folder first.

`scripts/env.sh [lane]` and `scripts/env.ps1` are optional. They point cargo at a shared Rust build folder on machines that have one, with a separate target folder per lane for parallel worktrees. On other machines they change nothing. You do not need them.

## Workspace layout

| Path | Start here if you want to |
|---|---|
| `crates/search-core` | Work on the query parser, matching, ranking or usage history. Pure logic without Windows calls; a good place to start. |
| `crates/index-engine` | Work on index storage, snapshots, live changes and the search over them. |
| `crates/launcher-core` | Work on settings, commands, web keywords, the calculator and saved history. |
| `crates/windows-platform` | Work on Win32, NTFS, Explorer, shell or input code. Keep unsafe code small and documented. |
| `crates/app` | Work on the program: `src` connects everything, `ui` holds the Slint windows, `examples` draws them with sample data. |
| `crates/bench` | Add or improve benchmarks. |
| `docs` | Read the [design documents](docs/README.md). |
| `site` | Edit the website: plain HTML and CSS, no build step. Open the files in a browser. The header and footer are repeated in each page. |
| `assets` | Find the logo and the screenshots. |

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

For a single crate, use `-p <crate>`, for example `cargo test -p search-core`. Tests that need a real desktop are marked `#[ignore]`; read their comment before you run them.

## Code style

`cargo fmt` with the settings in `rustfmt.toml` decides the layout. Beyond that:

- Names say what a thing is. Comments say what the code can not.
- No `unwrap` on anything that comes from Windows, a file or the user.
- Handles and COM objects are released on every path, through small wrapper types.
- Paths are passed as typed values, never pasted into a command line.

## Screenshots

If you change the interface, renew the pictures in the README and on the website:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\screenshots.ps1
```

It draws the windows off screen with made-up files and writes `assets/screenshots` and `site/img/shots`. It does not capture your desktop. Look at every changed picture before you commit it.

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
