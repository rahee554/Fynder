# Task ledger
All tasks planned; scaffold only. Dependencies refer to integration readiness, not permission to start against agreed mocks.

| ID | Task | Owner | Dependencies | State |
|---|---|---|---|---|
| SF-01 | Contracts and workspace | coordinator | none | Planned |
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
