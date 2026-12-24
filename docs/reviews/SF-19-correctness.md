# SF-19 round 1: correctness, resource use, simplification

Reviewed `a5ae8e7` (branch `sf-13-integration`). Security is out of scope. No product code changed. Nothing was run on the desktop: no windows, input, hooks or program starts.

Evidence marks: **[test]** reproduced by a temporary test (removed afterwards, lane `sf-19`); **[read]** from the code only.

Paths are relative to `crates/`.

## High

### H1. Alt+F4 kills the launcher or Explorer bar until restart [read]
`app/src/overlay.rs:162` (`attach`): no `on_close_requested` handler exists anywhere in `app/src`. Slint's default answer is `HideWindow`.
Sequence: launcher open, Alt+F4. Slint hides the window; `State.visible` stays true and nothing calls `show()` again (only `attach` does). Every later double Ctrl only uncloaks and activates a hidden window: nothing appears.
Fix: in `wire`, `on_close_requested` calls `dismiss(o, true)` and returns `KeepWindowShown`. Same for the widget.

### H2. A second double Ctrl (the default) makes the launcher vanish and keeps the keyboard [read]
`app/src/app.rs:285,579`, `app/src/deep.rs:25`, `app/src/settings_ui.rs:22`. `double_ctrl_again_deep` defaults to true. `launcher_to_deep` cloaks the launcher without restoring the foreground, then `Deep::open` does nothing. Keystrokes go to the invisible launcher. Same for Ctrl+F, Ctrl+, , the gear button, tray "Deep search" and "Settings".
Expected from unfinished SF-13b/c, but it must not ship: until `open` shows a window, do not dismiss with `restore = false`.

### H3. A rescan is silently lost when a command arrives during it [test]
`index-engine/src/engine.rs:522-531, 632-663, 678-686`. `Volume::send` cancels the running scan for every command. `scan` returns `Next::Poll`, and `Resume` (or unchanged `Rules`) returns nothing, so the scan never restarts. A replacement (turbo) scan is consumed for good.
Reproduced:
- `scan_with` running, then `resume(slot)`: after 200 ms `scans=1 state=Scanning`. The state stays "Scanning" (footer "Indexing ...") until a file changes.
- New exclusion `secret`, then `pause` + `resume` during the rescan: `key.txt` below `secret` is still found. `configure` changes are not applied until the next start.
Triggers in the app: tray "Resume indexing" (`pause_all(false)`), or any change of exclusions/priority folders while another volume rescans.
Fix: keep `scan_due: bool` in `Worker`, set when a scan is wanted, cleared on success; `poll` returns `Next::Scan(None)` while set. Do not call `interrupt.next()` for `Resume`.

## Medium

### M1. The widget hand-over loses the first character [test: reproduced on LauncherWindow, offscreen]
`app/ui/windows/launcher.slint` `prepare()` calls `field.select-all()`, and `app/src/app.rs:526-527` calls it after `set_text(text)`. Widget: type `re`; `r` opens the launcher selected, `e` replaces it. Result `e`.
Fix: call `ready()` before `set_text`.

### M2. Hidden window keeps the keyboard [read]
`input/window.rs:restore_foreground` hands out the remembered window once; `app/src/app.rs:513` does not remember our own windows. Widget or tray opens the launcher after the remembered window was used up, then Esc: `restore_foreground()` returns false, the cloaked launcher stays foreground. Also `overlay.rs:311-324`: `open_item` hides at once and restores only when the job ends; a launch on a dead share holds the keyboard for the whole time, and typing goes into the invisible field.
Fix: in `dismiss`/`open_item`, when restoring fails (or after about 1 s) give the foreground to the shell window or `ShowWindow(SW_HIDE)`/show cloaked.

### M3. A late worker result steals the focus or closes the launcher [read]
- `overlay.rs:419-427`: after the Windows menu, `_ => window::activate(o.hwnd())` runs even if the menu was cancelled by clicking another program, or the launcher was hidden meanwhile (double Ctrl). The second case focuses a cloaked window. `Rename` calls `start_rename` on a hidden window too. Fix: return early unless `o.is_visible()`; do not activate if another process is in front.
- `overlay.rs:320-323`: open something slow, double Ctrl again before it finishes: the launcher is now the foreground and equals `restore`, so `restore_foreground()` blurs and dismisses it. Fix: skip when the launcher is visible again (check on the UI thread).

### M4. Fuzzy pass returns the same file twice [test]
`index-engine/src/search.rs:550-556` (`Best::merge`, no de-duplication). Folder `abc`, file `a_b_c report`, query `abc report`: `(["\\abc\\a_b_c report", "\\abc\\a_b_c report"], 2)`. The exact pass matches `abc` through the parent, the fuzzy pass through the name. The Explorer bar shows both rows (the launcher de-duplicates by path).
Fix: in `score_fuzzy`, return `None` when every term that needed fuzzy also occurs in the parent names and `score` accepts the node; or de-duplicate by `record` in `everywhere` after the merge and recompute `total`.

### M5. An offline extra folder loses its index [read]
`app/src/core.rs:283-291`. An extra folder or share that `folder_root` can not open is absent from `found`, so the next `sync_volumes` (any index setting or drive change) calls `remove_volume(slot, true)` and deletes the snapshot. Contradicts "offline status and stale markers"; a NAS is rescanned completely when it returns. After a restart while offline it is not searchable at all.
Fix: keep entries whose folder is still listed in `settings.index.extra_folders`; forget only removed ones.

### M6. One preview thread per arrow key [read]
`app/src/preview.rs:88`, `launcher.slint select-by`. With the preview open, holding Down starts a thread per repeat; each decodes an image or lists a folder, none is cancelled. On a slow disk or share they pile up. The pane also keeps the old file after typing (no new request).
Fix: one preview thread with a latest-wins slot (as `Searcher`) and a `CancelToken`; close the preview or re-request on new rows.

### M7. Enter before the rows is dropped, and the old selection leaks into new results [test: dropped Enter reproduced on LauncherWindow; rest read]
`launcher.slint`/`explorer-bar.slint` `handle`: `activate` is only sent when `rows.length > 0`. In the bar after `TypeStart` the rows are empty, so a quick Enter typed into the window is lost (docs/UI.md point 5). In the launcher `hide` leaves the old model and `selected`; reopening, typing and pressing Enter with row 3 selected from last time either does nothing (`overlay.rs:294`, items empty) or opens row 3 of the previous text (`index == 0` is the only case held back).
Fix: send `activate(0)` when there are no rows; in `overlay.rs:287` hold every Enter while `shown != asked` unless the selection was moved since the last edit; in `hide`, clear the model, preview and selection (also frees icons while hidden).

### M8. Idle wakeups [read]
`windows-platform/src/fs/watch.rs:36,516`: every walked volume waits in 100 ms slices forever (10 wakeups/s each). `ntfs/mod.rs:89`: every journal volume waits in 200 ms slices (5/s each). `ARCHITECTURE`/`Provider::poll` ask for no idle spinning.
Fix: wait on the I/O event and a cancel event (`WaitForMultipleObjects`) until the poll deadline.

## Low
- `overlay.rs:358-378`: the action panel acts on `items[index]` at choose time. Open it before the reply arrives and the reply swaps the file under it. Fix: store the item in `fill_actions`.
- `overlay.rs:239`, `app.rs:hide`: `hide` keeps `asked`, so an in-flight reply fills the hidden window. Fix: `asked = next_number()`.
- `overlay.rs:311-312`: `own_command(Options)` opens settings, then `dismiss(o, true)` puts the old program in front of it.
- `app.rs:606-650` `type_start`: if `activate` fails, the bar stays visible without ever having focus, so no blur closes it; the next key starts a new capture and replaces the text. Fix: dismiss when `activate` returns false.
- `search.rs:209-211, 527-532` in `app`: a front window that is not Explorer gives `folder: None`, so every keystroke asks the Explorer service again (up to 1 s when Explorer is busy). Cache "looked up, none".
- `search.rs:203-210` (`app`): folder browsing uses `list_folder`, which ignores `show_hidden` (default off): Tab into `C:` shows `$Recycle.Bin`, `pagefile.sys`.
- `search.rs:plain` (`app`): `recent:`/`fav:` make the query not "plain", so favourite and recent apps are never listed by them.
- `engine.rs:752-754`: after `Failed`, an empty successful poll resets only `Offline`; the footer keeps "could not be indexed" until a change. Use `!= Ready`.
- `engine.rs:743` + `fs/watch.rs`: watcher overflow gives `Lost` and an immediate full rescan with no back-off; a busy share or exFAT drive can rescan continuously.
- `engine.rs:706`: `children()` scans every delta slot for every new folder under the read lock (unzip of 10k folders with 50k slots). For new slots `slot_children.get(&node)` answers it.
- `core.rs:398-409`: `rebuild` waits forever (2 wakeups/s) if the scan is lost (H3) or the volume stays offline; `rebuild` on a paused volume unpauses it (`engine.rs:570`).
- `core.rs:439` via `app.rs:own_command`: `rebuild_all` runs on the UI thread and takes `mounted`, which `sync_volumes` holds across `Journal::open` and a worker `join`. Run it with `core.run`.
- `ntfs/journal.rs` + `state.rs:466`: creating a hard link to a single-name file replaces the old name with the new one until the next full scan.

No `RefCell` double borrow was found: Slint `changed` handlers are deferred and no callback is fired by the setters used inside borrows. Lost or doubled keys in the capture hand-over: none found. Walker: reparse points are not followed (cloud folders excepted), long paths are opened relative to the parent, the bounded channel is dropped before the scope joins.

## PRODUCT.md features not reachable
- Deep search window and everything in it: multi-select, columns, filters, saved searches, context menu (stub).
- Settings window: exclusions, extra folders, drive switches, per-drive pause/rebuild, turbo scan button (`Core::turbo_scan`, `can_turbo`), shortcuts, keywords, custom commands and actions, theme, clear history, import/export (stubs).
- Not implemented: Pinyin, saved searches, stale/offline markers on results, portable option (only `FYNDER_DATA`), quick drive selection, launcher position dragging (`launcher_position` is read, never written).
- SEARCH.md: no query or folder-children cache; ranking has no Explorer-context or proximity share (the bar has a "This folder" section instead).
- Query history is recorded (`core.rs:547`) but nothing reads it.

## Safe to delete or simplify
- `QueryHistory` and its recording, unless a "recent searches" view is planned: it stores typed text nobody sees.
- `LauncherItem::title`/`subtitle` (`launcher-core/src/compose.rs:38-39`): always empty in the app.
- `overlay.rs:253-266`: `select` is always 0; drop it and the parameter of `show_items`.

## Test evidence
Temporary tests, `cargo test -p index-engine sf19 -- --nocapture --test-threads=1`: 2 passed, printed
`SF19 dup: (["\\abc\\a_b_c report", "\\abc\\a_b_c report"], 2)`,
`SF19 resume: scans=1 state=Scanning`,
`SF19 pause: hits=["F:\\secret\\key.txt"] scans=2`.
The full suites, clippy and fmt were not run: no product code changed.
UI, temporary example on an offscreen software platform (no window opened), `cargo run -p fynder --example tmp_sf19`, removed afterwards. Output:

```
SF19 widget handover: query after 'r' + 'e' = "e"
SF19 launcher Enter with no rows: activate calls = []
SF19 bar: query = "r"
SF19 bar Enter with no rows: activate calls = []
```

The first two lines reproduce M1 and the dropped Enter of M7. The two ExplorerBar lines are inconclusive: the typed `e` did not arrive either, so the harness did not deliver keys to that second window. The cause was not investigated; check it (for example in the render_ui harness) before relying on the bar path. The bar part of M7 rests on reading only.
