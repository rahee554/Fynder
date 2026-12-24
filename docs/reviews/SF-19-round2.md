# SF-19 round 2

Read-only review: nothing compiled or run. All verdicts come from the code. App: `a5ae8e7..9b8c972`. Engine and watcher: `96756b7..14805d3`. Paths relative to `crates/`; engine lines are as in `14805d3`.

## Integration
`14805d3` is not in `sf-13-integration` (`9b8c972`). H3, M4, M8 and the engine lows are fixed on its branch only. `git merge-tree` reports no conflict.

## Old findings
| Finding | State |
|---|---|
| H1 Alt+F4 | closed |
| H2 second double Ctrl | closed |
| H3 lost rescan | closed in `14805d3` |
| M1 widget hand-over | closed |
| M2 hidden window keeps keyboard | closed |
| M3 late results | closed |
| M4 duplicate rows | closed in `14805d3` |
| M5 offline folder | closed while running; see N4. After a restart while offline it is still not searchable (snapshot is kept) |
| M6 preview threads | closed |
| M7 early Enter, old selection | closed |
| M8 idle wakeups | closed in `14805d3` |
| Lows | closed: action subject, late reply, Options order, type_start, hidden files, fav/recent apps, Failed reset, has_children, rebuild wait/pause/UI thread. Hard link: documented only. Query history: still write-only |

No lost wake-up or deadlock found in `Interrupter`/`Wake` (hook set, event reset, then token check; events are manual-reset; the hook only calls `SetEvent`). Shutdown wakes every wait. Failing volumes wait 30-300 s; no busy loop found.

## New
**N1 medium** `index-engine/src/engine.rs:843-846`. A second loss while a rescan is held back makes the worker sleep for the whole back-off without polling. On a walked volume (exFAT, share, extra folder), a large unzip or checkout that overflows twice stops all live updates for up to 10 min, state still "Ready". NTFS journal drives are affected only by a journal wrap. Fix: wait `min(left, 2 s)`, keep the rescan time; consider a 2 min cap.

**N2 low** `engine.rs:771-800`. A command (Pause, Stop) during `fill_new_folders` cancels the listing after the cursor has moved: the folder's content stays missing until a rebuild (older behaviour). Fix: if the token was cancelled, set `due`.

**N3 low** `app/src/core.rs:323-338`. At start `note_opened_files` runs while indexes load or first-scan. Failed lookups are skipped but `seen_until` advances, so files opened while Fynder was closed are never taken. Fix: wait until no volume is starting or scanning.

**N4 low** `core.rs:390`, `settings_ui/model.rs:145`. A folder typed as `D:/Music` is stored as typed; the root is `D:\Music`. Offline, its index is deleted (M5 again), and `missing_folders` forces a sync every 60 s. Fix: turn `/` into `\` when adding and comparing.

**N5 low** `app/src/deep.rs:611-641`. An open (also minimized) deep window repeats the unlimited query every 700 ms while files change. Cost not measured. Fix: skip while minimized; wait at least 10x the last query time.

**N6 low** `deep/actions.rs:71`, `deep.rs` `answered`. Enter or double-click on a chosen row while a query is pending opens row 0 of the new list. Fix: as `moved` in overlay.rs.

**N7 low** `settings_ui.rs:335`, `core.rs:385`. `fill_volumes` (UI thread) locks `mounted`, which `sync_volumes` holds across `remove_volume`'s join. A slow share can freeze the UI. Fix: join outside the lock.

No new fault found in the preview queue, `activate`/`waiting`/`moved`/`subject`/`give_back`/`hide`, `may_save` or history locking.
