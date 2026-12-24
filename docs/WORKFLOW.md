<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="28"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Parallel agent workflow
Opus coordinator dispatches 10–16 agents when work exists, maximum 20 subject to actual runtime limits. Opus UI designer and independent security reviewer; Sonnet complex implementation; Haiku narrow changes, test fixtures and docs. No redundant agents on same files. Each assignment includes task ID, owned files, interface version, dependencies, tests, acceptance and expected patch. Use isolated worktrees, merge serially after review. Worktree changes to shared manifests/contracts require coordinator approval. Prefer small outputs: task ID, changed files, test commands/results, blockers. No giant transcript replication. Run targeted tests per task, then full integrated tests. Independent critique round: correctness, UX, performance and security; fix and re-review. If agents unavailable run same tasks sequentially, record actual execution. Do not mark done until real evidence. No infinite retries; after repeated failure document root cause and continue unrelated work.

## Lane rules (every implementation agent)
1. Work only in your own git worktree and only in the paths your task owns (docs/TASKS.md, "File ownership"). Contracts and `Cargo.toml` files belong to the coordinator: if one blocks you, work around it locally and report the exact change you need.
2. Build into your own lane, from Git Bash:
   `export CARGO_HOME=Z:/RUST/cargo SCCACHE_DIR=Z:/RUST/cache/sccache RUSTC_WRAPPER=Z:/RUST/tools/bin/sccache.exe CARGO_TARGET_DIR=Z:/RUST/builds/fynder-lanes/<task-id>`
   Build and test only your crate (`-p`), not the workspace.
3. This is the owner's live desktop. Automated tests must not send input, take the foreground, show windows, install global hooks, change the registry or clipboard, or start programs. Put such checks behind `#[ignore]` with a comment saying what to look for, and do not run them. Read-only inspection (window classes, volumes, journals, Start Menu) is fine. File system tests use a temp folder under `std::env::temp_dir()`, never the owner's files.
4. Never elevate, and never kill processes you did not start.
5. Before you finish: `cargo fmt`, `cargo clippy -p <crate> --all-targets -- -D warnings`, `cargo test -p <crate>`; then commit in your worktree with a message that starts with the task id. Do not push or merge.
6. Every `unsafe` block gets a `// SAFETY:` line. Handles and COM objects are released on every path (small RAII wrappers). No `unwrap` on anything that comes from Windows, a file or the user.
7. Code style: simple, few abstractions, no speculative options, comments only for what the code can not say.
8. Report back in at most 25 lines: branch and commit, files, public API (signatures), exact test commands with results, measured numbers, known gaps.
