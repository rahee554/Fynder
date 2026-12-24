<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="28"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Task ledger
States: Planned, In progress, Merged (targeted tests pass), Verified (reviewed on a real Windows run). Dependencies refer to integration readiness, not permission to start against agreed mocks.

| ID | Task | Owner | Dependencies | State |
|---|---|---|---|---|
| SF-01 | Contracts and workspace | coordinator | none | Merged |
| SF-02 | Query parser and scope routing | search-parser | 01 | Planned |
| SF-03 | Ranking and hot cache | ranking | 01 | Planned |
| SF-04 | Partition storage and snapshots | storage | 01 | Planned |
| SF-05 | NTFS and USN ingestion | ntfs | 01 | Planned |
| SF-06 | Fallback roots/network/watchers | filesystem | 01 | Planned |
| SF-07 | Launcher design and tokens | ui-designer | none | Planned |
| SF-08 | Slint launcher and deep search | ui-builder | 01,07 | Planned |
| SF-09 | Hotkey, tray, singleton, widget | windows-shell | 01 | Planned |
| SF-10 | Explorer and Quick Switch | explorer | 01 | Planned |
| SF-11 | Apps, actions, preview | actions | 01 | Planned |
| SF-12 | Settings, history, privacy | settings | 01 | Planned |
| SF-13 | Integration vertical slice | integrator | 02–12 | Planned |
| SF-14 | Fixtures and property tests | test-writer | 01 | Planned |
| SF-15 | Performance benchmarks | benchmark | 01 | Planned |
| SF-16 | Security review and fixes | security-reviewer | 13 | Planned |
| SF-17 | UX and parity review | ui-designer | 13 | Planned |
| SF-18 | Windows packaging and smoke | packaging | 13 | Planned |
| SF-19 | Final critique and release gates | coordinator | 14–18 | Planned |

For each task append owned paths, commit, test evidence, reviewer, remaining blockers. No task complete on mock-only evidence.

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
