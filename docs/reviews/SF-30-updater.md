# SF-19 round 3: last review before 0.1.0

Reviewed `b4cb320` (main). Everything here is **from reading the code**: no tests, builds or programs were run. Paths are relative to `crates/`.

**Verdict: 0.1.0 may be released.** 0 critical, 0 high, 1 medium, 10 low. M1 can lose user data and the fix is small, so it should go in first if there is time.

## A. Low findings that were not reviewed again

All fixes hold, with two remainders (N2, R3).

| Finding | State | Where |
|---|---|---|
| SF-16a S1 | closed | `shell/cmdline.rs` `prepare` refuses `{name}` for elevated batch files and `cmd`; the preview uses the same function |
| SF-16a S2 | closed | `shell/actions.rs`: `PathOnly` only for a batch file that is not run as administrator |
| SF-16a S3 | closed | `input/service.rs:644`: the icon id is told from a pointer position |
| SF-16b R2 | closed | `settings_ui/model.rs` `adopt` |
| SF-16b R3 | closed, one remainder | `record_open` writes only with history on; the settings page still says "History cleared" after a refusal (L6) |
| SF-16b R4 | closed | `ntfs/gate.rs`: first, last and middle folder, three must open |
| SF-16b R5 | closed | `fynder.iss` `OfferDataRemoval` deletes nothing in admin mode and names the folder |
| SF-16b R6 | closed | `app/src/core.rs:338-355` compares `seen_until` under the lock |
| SF-19 N1 | closed | `index-engine/src/engine.rs:913` waits at most 2 s |
| SF-19 N2 | closed, one remainder | lost again when the program quits (L1) |
| SF-19 N3 | closed | `app/src/core.rs:333` returns while busy |
| SF-19 N4 | closed | `sanitize_paths` in `launcher-core/src/settings.rs` |
| SF-19 N5 | closed | `app/src/deep.rs:644-680`: pause of 700 ms or 10 times the query |
| SF-19 N6 | closed | `app/src/deep/actions.rs` `activate` |
| SF-19 N7 | closed | the UI reads its own `volumes` lock, not `mounted` |

The later commits 867719f, f0d0f93 and 026e3f4 show no new problem.

## B. New findings

### M1 (medium). Favorites and history are overwritten when the file can not be read at start
`app/src/core.rs:141` drops the load note: `let (mut history, _) = history::load_history(..)`. For `Raw::Unreadable`, `launcher-core/src/history.rs:117` returns an empty history.
Trigger: a backup or sync program holds `history.json` without read sharing, or the read fails, while Fynder starts. Fynder runs with an empty history. The first opened item or visited folder sets `history_dirty`, and `save_history` (`core.rs:692`) replaces the good file, trying again until the lock is gone. `may_save` guards only against an unreadable settings file. Favorites are lost for good.
Fix: try again as `load_settings` does (10 times 100 ms). If it is still unreadable, do not write the history in this session, and tell the user.

### Low
- **L1** `index-engine/src/engine.rs:869` with `run` :559 and `pause` :662. A quit during `fill_new_folders` sets only `due`, which is not stored, while `save_delta` stores the cursor that has moved on. Trigger: on a journal drive, move a large folder out of an excluded place and quit at once. The rest of its content stays missing after the restart until a rebuild. Fix: also clear the cursor when cut short, so that the next start compares.
- **L2** `windows-platform/src/input/instance.rs:82`, `app/src/main.rs:90`. Starting again while the old copy is still ending fails after 2 s with only `eprintln!`, which a windowed program does not show. The same goes for every start error (data folder not writable, disk full). Fix: wait for the mutex when the window is gone, and show a message box.
- **L3** `app/src/core.rs:418`. Two external disks used one after the other under the same letter: the old volume stays mounted on that root, so its worker scans the new disk under the old key. Files show twice until Fynder restarts. Fix: `remove_volume(slot, false)` for a volume whose root now belongs to another key.
- **L4** `app/src/core.rs:221-235`. Every settings change runs on its own thread and configures the engine with its own copy. Two quick exclusion changes can finish in the wrong order, and the older one stays active until the next change or start. Fix: read the current settings inside, under one lock.
- **L5** `app/src/deep.rs:174`, `app/src/deep/query.rs:110`. An unreadable `saved-searches.txt` counts as empty, so the next saved search replaces all of them. Writes share one `.tmp` name without a lock. Fix: only "not found" means empty; use the atomic write of `persist` and one lock.
- **L6** `app/src/settings_ui.rs:232`. Says "History cleared" also when `clear_history` refused or saving failed. Fix: report the result.
- **L7** `windows-platform/src/input/service.rs:617`. `WM_ENDSESSION` only queues the exit and returns, after which Windows may end the process. Up to about 10 s of history or a new favorite is lost at sign-out. The index is safe. Fix: wait briefly for the history before returning.
- **L8** `app/src/core.rs:223,358`. `shutdown` does not wait for a settings thread, so a change made right before quitting can be lost. Fix: save pending settings in `shutdown`.
- **L9** `windows-platform/src/fs/watch.rs:59`, `ntfs/journal.rs:197`. Handles stay open on external drives and nothing answers the removal query of Windows, so "Safely remove" may report the drive as in use. Not tried on a real drive. Fix: register for the query and close the handles.
- **L10** `windows-platform/src/input/instance.rs`, `app/src/main.rs:29`. The single-instance lock is per session and user. Two signed-in users with one portable folder write the same index, history and settings; the last one wins. Fix: a lock file in the data folder, or say so in the README.

## Checked, nothing found
- Closing during the first index: the unfinished file is not valid and is removed at the next start.
- Damaged index files: accessors are bounds checked and the delta has a checksum.
- Settings and history are written through a temporary file and a rename.
- Typed keys are taken only in Explorer file lists, for at most 1.5 s.
- Opening checks path and kind first; "Delete" only uses the Recycle Bin.
- Walk and watcher memory is bounded.
- Setup asks a running copy to quit, waits up to 5 s, then uses the Restart Manager without force.

## Not covered
Not read, or only in part: most Slint files, `index-engine/src/search.rs`, `ntfs/mft.rs`, `ntfs/elevated.rs`, `shell/icons.rs`, `app` icon loading, most of `explorer/`, parts of `launcher-core/src/settings.rs`. No Setup page exists in the app; "setup" was taken as the installer and the settings window. Remaining `unwrap`/`expect` calls were counted but not all checked, so this is no proof that no panic is possible.

# SF-30: security review of the updater

Two rounds by reading the code, 2026-12-25: 487f274, then the fixes in 09c3ed4. The reviewer built and ran nothing. Result: 0.2.0 may be released.

| Finding | State |
|---|---|
| M1 (high) an update by itself could end a copy, move or delete started from Fynder | Closed: such work and its windows are noticed, and the update waits |
| M2 (medium) a check that ended during an installation could start a second one | Closed, with tests |
| M3 (medium) a link could be turned between checking Setup and starting it | Closed: started from the real path of the held file |
| M4 (medium) a Fynder run as administrator installed updates without a question | Closed: it only offers them |
| M5 (medium) a portable copy did not come back when the new program could not start | Closed: the old program comes back |
| L1 the new program was not flushed before it took the name | Closed |
| L2 the tray process loaded the network library | Closed: loaded late, from System32 only |
| L4, L5 a lost download, no free thread | Closed |
| L9 token kept in the release build | Closed |
| Second round: a waiting restart could be held up by a check that is due | Closed after the review |

## Accepted
- L3: `tar.exe` may not open a portable folder with characters outside the code page of the system. The update then fails and is offered again. Not tested.
- L6: a version found while the switch is turned off is still announced once.
- L7: metered connections are not recognised. A version is at most 64 MiB.
- L8: the update test is a manual gate before a tag, not part of the release workflow.
- A version that crashes within its first minute can not update itself again. Testing before the tag is the only protection.
