<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Status

[Release 0.5.7](https://github.com/rahee554/Fynder/releases/tag/v0.5.7), 2026-12-30, after [0.5.6](https://github.com/rahee554/Fynder/releases/tag/v0.5.6) of the same day, [0.5.5](https://github.com/rahee554/Fynder/releases/tag/v0.5.5), 2026-12-29, [0.5.1](https://github.com/rahee554/Fynder/releases/tag/v0.5.1), 2026-12-28, [0.4.0](https://github.com/rahee554/Fynder/releases/tag/v0.4.0), 2026-12-27, [0.3.0](https://github.com/rahee554/Fynder/releases/tag/v0.3.0), 2026-12-26, [0.2.0](https://github.com/rahee554/Fynder/releases/tag/v0.2.0), 2026-12-25, and [0.1.0](https://github.com/rahee554/Fynder/releases/tag/v0.1.0) of the same day. The gates and what was left out are in [TASKS.md](TASKS.md).

## Where things stand
- Live run on a hidden Windows 11 desktop (build 26300), release build of 9b8c972, 105-item sample index: launcher typing and arrow keys; Ctrl+, opens settings with all nine pages; closing hides it; tray menu opens and closes with Esc; tray > Settings works; a second start shows the launcher; Alt+F4 hides the launcher and it comes back; Ctrl+F opens deep search and typing gives results.
- Same run repeated with the release build of 9d12679: launcher, settings, second start, Alt+F4 and deep search work.
- Installer: installed, started, upgraded while running, quit and removed on a clean Windows Server of GitHub Actions (`scripts/test-installer.ps1`, f0d0f93). That run starts Fynder in the background as sign-in does and checks that no window shows.
- Live test with real keys and clicks (`scripts/test-live.ps1`, workflow Live) on Windows Server 2025 of GitHub Actions, 21533d9, three runs, 80 checks each, all passed ([one of them](https://github.com/rahee554/Fynder/actions/runs/51679375320)): double Ctrl and what must not trigger it; open, reveal, previews and actions in the launcher; typing in an Explorer folder, in This PC and on the desktop; no reaction in the address bar, the search box and while renaming; Ctrl+G and picking in new, old and save dialogs; deep search, settings and the tray menu. Only difference to the released program: it takes the keys that the test sends for typed ones. Before them, one run of the same program missed its very first double Ctrl, on a machine that had just started; the cause is not known.
- New in 0.2.0: Places (Ctrl+B), favorites, Pinyin and own filters. Live test in the same way: 32 more checks passed, and the five groups above passed again ([run](https://github.com/rahee554/Fynder/actions/runs/51680252855)).
- Automatic updates, new in 0.2.0 (`scripts/test-update.ps1`, workflow Live, group update): an installed, an all-users and a portable copy replace themselves and start again; a wrong hash, a wrong size and a false version are refused; the process in the tray loads no network code ([run](https://github.com/rahee554/Fynder/actions/runs/51705004136) at 7e87261, repeated after the review fixes before the tag).
- Not run live: Explorer tabs of Windows 11, Quick Switch without Ctrl+G, drag and drop, the widget, the installer on a personal PC.
- Review status: no critical, high or medium finding is open in the latest round for each review track (docs/reviews). The low findings of the last rounds are fixed too; what is accepted is listed in docs/SECURITY.md.

- New in 0.3.0 (SF-31 to SF-37, 2026-12-26): 492 tests passed, 0 failed, 21 ignored; clippy without warnings; the window pictures with their key checks passed on Windows 11. `scripts/package.ps1` made a test setup (7.91 MB) and zip (7.99 MB); the setup was not run.
- Live run of that work on a hidden Windows 11 desktop, a release build beside the installed 0.2.0 with a data folder of its own: six real indexes of 0.2.0 (copies) were searchable at once and were replaced one after the other while drives E:, F:, H:, I:, J:, Z: and the personal folders were read. Seen in pictures: the right folder first, a typing error under "Similar names", `E:` with the drive on top, Tab into it with "Everywhere else", Esc step by step, `image:`, `video:`, `hidden:`, "Found in hidden folders", DLL files of a program folder left out, the folder menu with VS Code and terminal, deep search, the pages Indexing, Search and About, a clean quit. With the finished index of 598,234 items: 21 MB of private memory; 0.1 s of processor time in 30 s without use.
- Not run live in it: opening VS Code, a terminal or a new Explorer window, the Explorer bar, visited folders, C: and G: switched on, the links of the About page, a screen reader.

- New in 0.4.0 (SF-38, 2026-12-26): 500 tests passed, 0 failed, 21 ignored; clippy without warnings; the window pictures with their key and mouse checks passed on Windows 11.
- Live run of it on a hidden Windows 11 desktop, a debug build with a data folder and files of its own: ticking with Shift and Ctrl and the arrow keys, Esc, "Copy to" a folder with its question (the files were there afterwards), tagging two items, `tag:work` and the list of tags, an update from a local server and its message in the bottom right corner. This was before the fixes of the review; after them only the tests and window checks ran.
- Not run live in it: a drag with a real mouse into another program, "Move to", "Choose a folder", that the message leaves the keyboard alone (a hidden desktop counts as busy, so the wait for full-screen programs was switched off for that run), and `scripts/test-live.ps1` and `scripts/test-update.ps1`, which were adapted.

- New in 0.5.1 (SF-39, 2026-12-27): 517 tests passed, 0 failed, 21 ignored; clippy without warnings; the window pictures with their key checks, among them renaming several, passed on Windows 11.
- Live run of it on a hidden Windows 11 desktop, a debug build with a data folder and files of its own: renaming four files in two folders and undoing it, "Move to" with its question and undoing it (the files were where they belong after each step), putting items of two searches in the basket, showing it alone and with a search, the export menu, the file with the window size, a clean quit. The first run crashed at the basket; that was fixed before this one. After it, only the retry of a failed undo of renaming and one message were changed; tests and window checks ran again, the live run did not.
- Not run live in it: saving or copying an export, undoing a copy, the message about shortcuts that other programs hold, ticks taken along from the launcher, the window position with several monitors.

- 0.5.0 was tagged but never published: two tests of copying and moving failed on GitHub, where the folder for temporary files is given with short names (`RUNNER~1`). The files were copied, but Undo was missing. Fixed in 0.5.1 with a test that uses short names; all tests with such a folder on Windows 11 (2026-12-28): 530 passed, 0 failed, 22 ignored; clippy without warnings.
- New in 0.5.1 (SF-40 to SF-42, 2026-12-27): 529 tests passed, 0 failed, 22 ignored; clippy without warnings; the window pictures with their key checks passed on Windows 11.
- Live run of the Explorer bar on a hidden Windows 11 desktop, a release build with marks in it to take times, beside copies of real 0.4.0 indexes: the indexes were searchable at once, and seven small ones were built again with the new rules within seconds and noted as checked. A search took 3 to 17 ms from its start until the rows were set. The bar grew and shrank with its results in eight of eight cases, in the dark theme and with Liquid Glass, and opened small with the new text. Pictures of the bar taken every 90 ms showed one picture of the old size after it grows, black where it is new.
- The empty bar that the owner saw in 0.4.0 could not be made to stay on screen, with the old code either. What was seen and is fixed: when it opened again, its first picture was the tall, emptied one of the last search. If it stays empty with the next version too, the cause is still open.
- Not run live in it: "Bring files here", the hints while Ctrl is held and Ctrl+C, Ctrl+X, Ctrl+H with real keys (their key checks passed), Liquid Glass over a real desktop, an Explorer that hangs, the check of large drives until its end.

- New in 0.5.5 (SF-43 to SF-47, 2026-12-28): 573 tests passed, 0 failed, 23 ignored; clippy without warnings; the window pictures with their key checks passed on Windows 11.
- Live run of it on a hidden Windows 11 desktop, a release build with a data folder and files of its own: the chart, `lms app.css`, the tidy-up list, three copies of a file found with all but one ticked, the question before deleting (cancelled), Alt with a letter that has no meaning, F5 on a folder that is read by walking, settings, a clean quit; 22 to 23 MB private memory. That run showed too high numbers on the filter buttons; they were fixed after it, and a second run with the new build showed the right ones, with `lms`, `lms video:`, `lms ext:pdf` and `a`.
- Files in dialogs: with a real Open dialog and 400 files on a hidden desktop the file was marked after 100 to 294 ms.
- A debug build beside the installed 0.5.1, with the owner's own data (2026-12-29): the installed one quit within 1.2 s, the new one went on with its indexes, and no drive index was built again. `scripts/debug.ps1` replaced a running debug build.
- 0.5.5 before its tag (2026-12-29): all tests again with a temporary folder given by a short name (`RUNNER~1`, as on GitHub): 573 passed, 0 failed, 23 ignored.
- Website: links and anchors checked; no overflow and no broken picture on six pages at 375, 768 and 1280 px.
- Engine with 5 million made-up records: a word with a type that also looks into folders takes 3.7 ms (median).
- Not run live in it: a drag with a real mouse, duplicates to the Recycle Bin, dialogs and Ctrl with Shift twice on a real desktop, a maximized window beside a taskbar that hides, `scripts/test-live.ps1`.

- New in 0.5.6 (SF-48, 2026-12-29): 574 tests passed, 0 failed, 23 ignored; clippy without warnings. With the owner's data: a new build took over from the installed 0.5.5 in 1.8 s, a second copy in another folder from the first in 3.0 s, a second start of the same file changed nothing, and no index was built again. Not run: a copy that is asked to go while it copies files.
- New in 0.5.6 (SF-49, SF-50, 2026-12-29): 576 tests passed, 0 failed, 23 ignored; clippy without warnings with Rust 1.101.0; the window pictures with their key checks passed. Live run on a hidden Windows 11 desktop, a debug build with files of its own: Alt+D without a search listed three copies of a file, "Empty files" listed the three stray ones and not `__init__.py`, `.gitkeep`, a lock file and a file made just before; tick all, Esc back to the start page, a clean quit. Not run: moving empty files to the Recycle Bin.
- 0.5.6 before its tag (2026-12-30): all tests again with a temporary folder given by a short name: 576 passed, 0 failed, 23 ignored; changelog, docs, features and start page of the website without overflow and broken pictures at 375 and 1280 px.

- New in 0.5.7 (SF-51, SF-52, 2026-12-30): 584 tests passed, 0 failed, 24 ignored, with a temporary folder given by a short name; clippy without warnings; the window pictures with their key checks passed; website links checked, no overflow or broken picture on five pages at 375 and 1280 px.
- Live run of it on a hidden Windows 11 desktop, a debug build with a data folder and files of its own: "Find duplicates" in the actions of a folder listed its two groups, with the copies outside of the folder first and not ticked, and nothing that has copies only elsewhere; two files went to the Recycle Bin, with the bar and the result. Shift+Delete removed 12,000 empty files and folders, then 6,002, with the number that was done and the result; a file that another program had open stayed and was named as in use; files that are empty on purpose stayed. The first run showed empty rows while files went; the list now holds still, seen in the second run.
- Not run live in it: "Stop", an item that the Recycle Bin can not take, choosing a folder in the menu "In".

## Search on a real index (0.3.0)
Engine alone, release build, 4 threads, a copy of a real index in format 3: 2.9 million items on one drive, 2026-12-26. Median of 21, other programs running.

| Search | Time |
|---|---|
| Start until the first search is possible | 20 ms |
| `rust projects` (the folder Rust Projects is first) | 7.7 ms |
| `G: rust` (the same folder is first) | 4.8 ms |
| `config`, 19,585 matches | 6.7 ms |
| `video:` | 5.8 ms |
| `r`, 1.4 million matches | 57 ms |
| `rsut projects` (typing error, Rust Projects is first) | 93 ms |
| `chrome settings`, nothing has both words | 161 ms |

## Memory and CPU
Private working set unless noted, release build of 9d12679, Windows 11 build 26300, a busy machine.

| Situation | 8 real drives, 7.4 million items, index 618 MB | Sample index, 105 items |
|---|---|---|
| In the tray | 12.9 to 16.5 MB (private bytes 18 to 22) | 1.2 MB (private bytes 11.9) |
| Launcher open | 16.5 MB | 2.7 MB |
| After four searches | 19.7 MB | 9.3 MB |
| Deep search | 26.9 MB (peak private bytes 105 during searches) | 13.0 MB |
| Hidden again | 8.1 MB after 30 s, 20.7 MB after 150 s (see below) | 2.5 MB after 75 s |
| Peak private bytes at the start | 18 MB, 23 MB in the first two minutes | not recorded |

- A ninth drive on a slow hard disk was in its first scan during the whole run, with other programs using the same disk. That scan is part of the numbers after 150 s, and the processor use seen in the tray (3.4 % of one core) is not an idle value. The idle value is not measured.
- Deep searches over all eight drives: 6, 27, 21 and 8 ms, as shown in the window.
- An earlier run with 7 drives, 4.5 million items: 8 to 12 MB in the tray, 25.8 MB in deep search.
- First index, without administrator rights: system SSD with 4.3 million items about 2 minutes; 2.9 million items on the busy hard disk 100 minutes; peak private bytes 505 MB.
- Synthetic index of 4 million items (index-engine, SF-17a): a restart with nothing changed needs 3.4 MiB of extra memory (455 before) and writes no index file; a full build 216 MiB (453 before).
- Before SF-17a and SF-17b (a32620d, 8 drives, 5.5 million items): in the tray 27 to 33 MB, peak private memory 72 MB at the start and 824 MB during the first full index.
- Program alone (105-item sample index, a32620d): 10 MB private memory; 0.8 to 4 MB private working set while hidden.
- Earlier preview (a5ae8e7, Windows 11, 105-item sample index): idle private working set 1.4 to 1.7 MB; 9.2 MB in use. Not representative of real drives.
- Real C: drive, walker only, no admin, first scan: 4.57 million entries in 50.6 s and 23.5 s (two runs, a5ae8e7).
- Turbo scan with real elevation: not run.

## Speed
`bench synth` (benchmarks/README.md) at 7c2d2bf on a GitHub Actions server: AMD EPYC 7763, 4 threads, 16 GB, Windows Server 2025, Rust 1.101.0. Made-up names on two drives, three runs of 200 repetitions; worst p95 of the three runs. Times are of the engine: no window, no reading of a real drive.

| | 100,000 | 1 million | 5 million | Target at 1 million |
|---|---|---|---|---|
| Common word | 0.2 ms | 0.7 ms | 4.2 ms | 50 ms |
| Two words | 0.3 ms | 1.3 ms | 9.1 ms | 50 ms |
| One letter (65 % of all names match) | 3.3 ms | 21.0 ms | 127 ms | 50 ms |
| Size and date filters | 1.2 ms | 11.3 ms | 58 ms | 50 ms |
| One folder | 0.3 ms | 1.2 ms | 16.4 ms | 20 ms |
| Typing: last key to result | 0.3 ms | 0.9 ms | 3.4 ms | |
| A change on the drive can be found after | 0.7 ms | 1.1 ms | 4.3 ms | |
| Start with a saved index, to the first answer (longest) | 3 ms | 7 ms | 27 ms | |
| First index (longest) | 0.15 s | 1.0 s | 5.3 s | |
| Private working set after all queries | 1.5 MiB | 2.4 MiB | 4.0 MiB | 50 MiB |
| Index files | 6 MiB | 63 MiB | 313 MiB | |

Idle CPU of the engine: 0 to 0.16 % of one core over 20 s, target 0.5 %. The time from a key press to the picture on the screen is not measured.

## Evidence log
| Commit | Command or action | Result | Scope |
|---|---|---|---|
| a5ae8e7 | `cargo test --workspace` | 254 passed, 0 failed, 18 ignored | whole workspace |
| 81da7a7 | `cargo test -p windows-platform` | 119 passed | windows-platform |
| 4b2c8e5 | index-engine, launcher-core, windows-platform tests | 17; 89; 124 passed (17 ignored) | three crates |
| 92f8274 | `cargo test -p windows-platform` | 144 passed, 0 failed, 17 ignored | windows-platform |
| 9b8c972 | Release build, live run (above) | see Where things stand | launcher, settings, tray, deep search |
| a32620d | `cargo test --workspace` | 323 passed, 0 failed, 18 ignored | whole workspace |
| 1c0d032 | Clippy with warnings as errors | clean | fynder and windows-platform; one finding of the workspace run at a32620d is fixed in 4ee06d2 |
| d2cc570 | index-engine, bench, windows-platform tests | 42; 5; 156 passed (19 ignored) | SF-17a |
| 54497fc | `cargo test -p windows-platform` | 159 passed, 0 failed, 19 ignored | SF-17b |
| 5efcb5a and app changes | `cargo test --workspace`, clippy, fmt | 341 passed, 0 failed, 20 ignored; clean | whole workspace |
| 0c17e60, 807ff09, 7c2d2bf, 0109fda | GitHub Actions, CI workflow: fmt, clippy, tests, release build | all passed | whole workspace |
| f0d0f93 | GitHub Actions, Release workflow: package and installer test | passed | setup, zip, install, upgrade, uninstall |
| 21533d9 | GitHub Actions, Live workflow: launcher, Explorer bar, dialogs, windows, Explorer functions | all passed | real keys and clicks |
| f284231 | GitHub Actions, CI and Live workflows | all passed | after 0.1.0: the state with the review fixes of SF-28 |
| 62fc6fe (temporary, never merged) | The test for the possible hang, on the code before the fix | failed after 120 s, as expected; it passes with the fix | SF-28 |
| 829102a | GitHub Actions, CI workflow | one test failed: the icon cache got no icon within 20 s; not seen in the runs before or after | the cause is not known; lookups are now tried again |
| 06f5e5f (run from a temporary branch, same program code) | GitHub Actions, Live workflow: the five groups and Places | all passed | after 0.1.0: Places, favorites, Pinyin, filters |
| 4096064, tag `v0.1.0` | GitHub Actions, Release workflow ([run](https://github.com/rahee554/Fynder/actions/runs/51681326655)): fmt, clippy, tests, build, installer test, publishing | all passed | the published files: setup 7.62 MB, zip 7.70 MB; checksums match after a download, Windows Defender finds nothing |
| 7e87261 | GitHub Actions, Live workflow: all seven groups | all passed | 0.2.0 before the review fixes |
| 8510310 | GitHub Actions, CI and packaging workflows | all passed | the same; installer test with the upgrade from 0.1.0 |
| 39e51d4, tag `v0.2.0` | GitHub Actions: CI, Live with all seven groups ([run](https://github.com/rahee554/Fynder/actions/runs/51723495618)), Release ([run](https://github.com/rahee554/Fynder/actions/runs/51724697528)) with the installer test | all passed | the published files: setup 7.78 MB, zip 7.95 MB; checksums match after a download and equal `latest.json` on the website, Windows Defender finds nothing |
| e2f967a, tag `v0.3.0` | GitHub Actions: CI, Release ([run](https://github.com/rahee554/Fynder/actions/runs/51947019408)) with the installer test | all passed | the published files: setup 7.89 MB, zip 8.15 MB; checksums match after a download and equal `latest.json` on the website. The Live workflow was cancelled by the owner before it had results, so the live tests with real keys, and the update of an installed copy, were not run for this version |
| ee728c8, tag `v0.4.0` | GitHub Actions: CI ([run](https://github.com/rahee554/Fynder/actions/runs/52004995058)), Release ([run](https://github.com/rahee554/Fynder/actions/runs/52006113728)) with the installer test | all passed | the published files: setup 7.98 MB, zip 8.29 MB; checksums match after a download and equal `latest.json` on the website. The Live workflow, and the update of an installed copy, were not run for this version |
| 7556fcf, tag `v0.5.0` | GitHub Actions: Release ([run](https://github.com/rahee554/Fynder/actions/runs/52279345213)) | two tests failed, nothing published | fixed in 1fab7c0 |
| 1fab7c0, tag `v0.5.1` | GitHub Actions: CI ([run](https://github.com/rahee554/Fynder/actions/runs/52282902062)), Release ([run](https://github.com/rahee554/Fynder/actions/runs/52283956206)) with the installer test | all passed | the published files: setup 8.08 MB, zip 8.47 MB; the checksums that GitHub gives for them equal `SHA256SUMS.txt` and `latest.json` on the website. The files were not downloaded and scanned. The Live workflow, and the update of an installed copy, were not run for this version |
| 6a081ae, tag `v0.5.5` | GitHub Actions: CI ([run](https://github.com/rahee554/Fynder/actions/runs/52509503513)), Release ([run](https://github.com/rahee554/Fynder/actions/runs/52511175006)) with the installer test | all passed | the published files: setup 8.22 MB, zip 8.72 MB; the checksums that GitHub gives for them equal `SHA256SUMS.txt` and `latest.json` on the website. The files were not downloaded and scanned. The Live workflow, and the update of an installed copy, were not run for this version |
| a6f0a4a, tag `v0.5.6` | GitHub Actions: CI ([run](https://github.com/rahee554/Fynder/actions/runs/52606760156)), Release ([run](https://github.com/rahee554/Fynder/actions/runs/52608594813)) with the installer test | all passed | the published files: setup 8.23 MB, zip 8.74 MB; the checksums that GitHub gives for them equal `SHA256SUMS.txt` and `latest.json` on the website. The files were not downloaded and scanned. The Live workflow, and the update of an installed copy, were not run for this version |
| fadba20, tag `v0.5.7` | GitHub Actions: CI ([run](https://github.com/rahee554/Fynder/actions/runs/52735602856)), Release ([run](https://github.com/rahee554/Fynder/actions/runs/52738122472)) with the installer test | all passed | the published files: setup 8.26 MB, zip 8.79 MB, each under two names with the same checksum; the checksums that GitHub gives for them equal `SHA256SUMS.txt` and `latest.json` on the website, whose links have the names with the version. The files were not downloaded and scanned. The Live workflow, and the update of an installed copy, were not run for this version |
| a32620d | Installer build by `scripts/package.ps1` | setup 7.11 MB, zip 6.97 MB | not installed or published; the build after 4ee06d2 no longer needs the Visual C++ runtime |

## Not done for 0.1.0
- Installer as a standard user with an administrator prompt, and on Windows 10 and 11 (tested on Windows Server as administrator only).
- Code signing (installer and zip are unsigned; SmartScreen warns).
- A look by the reviewers at the fixes for the last low findings (SF-16a S1 to S3, SF-16b R2 to R6, SF-19 N1 to N7).
- Screen reader, IME and touch tests.
- SF-19 round 3: L3 (two external disks under one letter), L9 ("Safely remove" with open handles) and L10 (one portable folder used by two signed-in users).
- The time until a window is drawn, and the idle CPU of the whole program over 5 minutes, on a quiet computer.
