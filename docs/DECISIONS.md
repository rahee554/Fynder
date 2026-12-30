<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Decision log
- Product name: **Fynder** (owner decision, 2026-12-24; formerly the working name "SwiftFind").
- Windows x64 first, ARM64 later.
- Native Slint, no browser UI.
- Local metadata search, no content indexing or AI in initial scope.
- Safe development permissions; no automatic elevation.
- Storage engine to be selected by benchmark.
- All performance numbers are targets until measured.

## 2026-12-24 — architecture lock (SF-01)
- **Index storage:** own format, not SQLite/redb. Per volume one immutable memory-mapped snapshot (struct of arrays, folder pre-order) plus a small in-memory delta with tombstones; compaction rewrites the snapshot in the background. Start-up maps the file and can search at once; idle pages can be dropped by the OS. Pre-order makes a folder subtree one contiguous record range, so `E:\Projects x` scans only that range.
- **Matching:** SIMD substring scan over a length-preserving case-folded name blob; no n-gram index until a benchmark shows the need. Fuzzy only runs when substring results do not fill the page, prefiltered by a 32-bit character mask.
- **First index without admin:** parallel directory walk that reads NTFS file ids, then unprivileged USN journal reads for live updates. **Optional turbo scan:** the user explicitly presses a button, one UAC prompt starts a short-lived elevated copy of our exe that reads the MFT and streams entries over a named pipe restricted to the user. No service, nothing elevated stays resident, no silent elevation.
- **Access checks:** the index only holds names that this user may list. A normal scan runs with the user's rights; the turbo scan drops names of folders the user may not list before they are stored.
- **UI renderer:** Slint software renderer. A GPU context costs far more memory than a 620 px launcher is worth.
- **Type-to-search:** a low-level keyboard hook swallows a key only when a file list in Explorer, the desktop or a standard file dialog has keyboard focus. Nothing typed elsewhere is read into a buffer, stored or logged.
- **Settings:** JSON in the per-user data folder. No TOML dependency.
- **Builds:** `CARGO_TARGET_DIR` and `CARGO_HOME` live in the machine's shared Rust root (`Z:\RUST`); scripts honour `RUST_SHARED_ROOT` and fall back to cargo defaults.
- **Slint licence:** GPLv3, royalty-free (needs attribution in the About page) or commercial. The About page shows the attribution; the owner picks the licence before public release.

## 2026-12-24: integration (SF-13)
- **Explorer bar order (owner decision):** in a folder or drive, results come in the order this folder, this drive, other drives, with at least two rows for every section that has something. On the desktop, in This PC and in Home all drives are searched alike. A place typed into the query (`D: report`) wins over the place on screen.
- **Visited folders (owner decision):** Fynder remembers the folder in the front Explorer window once it has been there for about two seconds, and takes over the "recently used" list that Windows keeps. Both only for items that are in the index, stored on this PC, and off when the history switch is off. A visit counts 0.3 of an open; items directly inside a visited folder get up to 300 points. No extra hook: the existing 2-second maintenance tick compares the front window's title.
- **Shift+Enter (owner decision; Ctrl+Enter until 0.3.0):** always shows the location of the selected row, also when Enter is set to select instead of open. Ctrl+Enter opens a folder in a new window, and a file always opens with it.
- **Tab:** goes into a folder (the scope becomes that folder) or completes the text; Right or Ctrl+O opens the actions.
- **Dangerous actions** (recycle, run as administrator from a custom action, shut down, restart, sign out) ask first. "Cancel" is preselected, so a second Enter by accident does nothing.
- **Quick Switch (Ctrl+G)** is only registered while a file dialog is in front, so other programs keep the shortcut.
- **Turbo scan** starts one elevated helper with one UAC prompt for all drives. Before a name reaches the index, the helper's data is checked against the folder's security descriptor: names in folders that this user may not list are dropped, so results need no check when they are shown.
- **Change journal without admin** gives no names (Windows blanks them), so changed records are resolved by file id with the user's own rights.
- **Calculator:** units are 1024 based, trigonometry is in radians, `log` is base 10, `a+b%` adds b percent of a.
- **Ranking:** apps get 500 points over files, less than the gap between two match tiers. Usage adds at most what one tier is worth, and a pick for the same query counts more than frequency.
- **Licence:** MIT for our code by default; the owner can change it before the first release.
- **Turbo scan only from a protected folder:** Fynder asks for administrator rights only when neither its program file nor its folder can be changed without them. From a per-user installation another program of the user could swap the file and wait for the prompt. The installer therefore uses Program Files (changed on 2026-12-25, see "Installer"); without the turbo scan Fynder indexes without administrator rights.
- **Imported settings** never switch on something that runs or sends: imported commands, actions and changed web keywords arrive switched off, and the result list always names the web site that a keyword leads to.
- **Unreadable settings:** if another program holds the settings file at the start, Fynder indexes and saves nothing in that session, because it can not know what the user excluded. A damaged file is set aside; the defaults apply with history off.
- **Accepted rest of the access check:** if an administrator changes only the rights of a drive's root folder, folders below it that do not inherit rights stay in the index until the next rebuild. Windows lets the user open such folders by name anyway.

## 2026-12-24: brand
- **Logo (owner decision):** a blue folder with a search lens replaces the F with the amber lens, which was hard to see on dark backgrounds. The owner picked it from six drawings. The amber accent is gone; the website uses the new blues and Outfit for its headings. `assets/brand/build.py` draws every file.
- **Custom actions:** a batch file or `cmd` started from an action finds programs on PATH only, not next to the selected file. The rule is set for that start and not for the whole of Fynder, because a command prompt opened from Fynder would inherit it. As administrator, bare program names are looked up in the Windows folders only.
- **Tray clicks:** if the taskbar promises the newer click messages and sends none within 0.3 seconds, Fynder uses the plain mouse messages. Some taskbar replacements behave like that.
- **C runtime linked in:** `.cargo/config.toml` builds with `+crt-static`. Without it `fynder.exe` needs `VCRUNTIME140.dll`, which a fresh Windows does not have, and the load flag 0x800 (System32 only) rules out a copy next to the program.
- **Memory of a scan:** a full index is written to disk section by section and never held twice. When an index exists, a rescan compares each folder with it and keeps only the differences, so that a drive without a change journal does not cost a second index in memory and a rewritten file at every start. Scans run one at a time per physical disk.
- **Index once (owner):** a full index is built the first time, when the user asks for a rebuild, or when the file is missing, damaged or of an older format. Otherwise the saved index is used at once and only changes are followed: from the NTFS journal, or by a quiet comparing walk where there is no journal.
- **Accepted rest of the comparison:** a server that gives several folders the same id, with more than 50,000 entries below them, is indexed in full at every start. A folder that can not be read for a reason other than a lost drive leaves the index until it can be read again.
- **Scans and disks:** a full scan waits only for another full scan on the same physical disk; a check waits for both. The turbo scan takes no turn: the user starts it, and it is short.
- **Installer (owner):** it installs to `C:\Program Files\Fynder` with one administrator prompt; start with Windows and the desktop shortcut are ticked for a first installation. This replaces the installation for one user, which stays as the switch `/CURRENTUSER`. The file names have no version, so that links to the latest release stay valid.
- **0.1.0 is a full release, not a pre-release:** the owner wants the download to show on the repository page, and links to the latest release skip pre-releases. Tags with a suffix, such as `-rc1`, stay pre-releases.
- **Closed windows:** 60 seconds after closing, deep search and settings are removed from memory. Deep search keeps its size, columns and preview; settings opens in the middle of the monitor with the pointer.

## 2026-12-26: closed folders (SF-35)
- **Found, not indexed (owner).** Dependency, build and version control folders and the run-time files of program packages are left out, on by default, with one switch. Rules and lists are in docs/ARCHITECTURE.md, "Closed folders".
- **Evidence over names.** `target`, `build`, `bin`, `obj` and `vendor` close only beside the project file that makes them.
- **A package loses file types, not folders.** Closing sub folders that hold mostly run-time files would need a look at whole subtrees and could hide a user's file. Leaving out the run-time files alone saves nearly as many records.
- **Index format 4.** Older indexes are built again once.

## 2026-12-25: places (SF-25)
- **One list for favorites, drives and recent folders**, on Ctrl+B in the launcher and the Explorer bar, instead of a menu, a window or a sidebar. It reuses the scope chip, the sections and the rows, and keeps nothing in memory while hidden except the free space of each drive.
- **One word:** a folder bookmark is a favorite. There is one store (the usage history file), one star and one key, Ctrl+D, as in browsers. Ctrl+B is their key for bookmarks too.
- **Order of the user:** `UsageEntry.order` keeps the favorites in place whatever is opened. Favorites from 0.1.0 have no order: they come first, by path, as before. An older Fynder ignores the field.
- **Places act on the window below, also from the launcher.** Ordinary launcher results still open on their own. In a dialog the keyboard is usually in the name field, where typing must not start a search, so the launcher is the way in.
- **Free space** is asked on one thread per drive, never twice at once, because a sleeping disk or a dead server can take many seconds. The call is `windows_platform::fs::volumes::free_space`.
- **Favorites follow their folder.** The path comes first, because many programs save by renaming the old file and writing a new one, but only on the same volume, because another stick can have the same letter. Then the stable id (`Engine::lookup_id`) finds a renamed folder or another drive letter. What changed is written back.
- **No second window after a timeout.** The disk is asked before the job goes to the Explorer worker. A window that has begun and does not answer in time still gets there, so no other one opens. A file dialog that does not follow in time is reported.
- **Drives that can not be read** (locked by BitLocker) are listed when they are built in. Opening one skips the check that reads the drive, so that Windows can ask for the key; this was not run on a locked drive. Empty card readers are left out. Windows does not say when such a drive becomes readable, so opening Places looks again in the background.
- **Drives are no favorites:** they are always in the list, and the favorites store only holds what the index knows.

## 2026-12-25: updates (SF-29)
- **Updates by themselves (owner).** Fynder looks a minute after it starts and then once a day (since SF-38 every four hours), and installs what it finds. One switch turns it off. It is the only thing that goes online by itself.
- **Install for the user by default (owner).** This replaces the installer decision of the same day (Program Files with one administrator prompt). The reason is updates without any question. The price: the turbo scan needs the installation for all users, and the program in the user's folder can be replaced by other programs of that user. An existing copy in Program Files stays there, and Setup never makes a second copy of the other kind.
- **Not `C:\ProgramData`:** every account may create files there (`icacls`: `BUILTIN\Users:(CI)(WD,AD)`), so it is no place for a program.
- **No service with full rights.** A service that installs without asking would have to run all the time with the highest rights and take a file from a user's process. That is a way to take over the computer, and Fynder has no service at all.
- **A separate, short-lived process** does the looking and downloading. The one in the tray never loads the network code, so its memory does not grow, and a fault in that code does not take it down.
- **For all users a click:** Windows asks for permission, and a question that appears by itself would be refused or, worse, accepted by habit. So Fynder downloads, checks and offers "Update now".

## 2026-12-26: finding what is on screen, drives, folder actions (SF-31)
- **The name beats the path.** `Rust Projects` lost to files named `rust…` in a folder `…projects`. All words in the name now always go before words found in a parent folder.
- **The open folder first.** Items directly in it get a bonus larger than any match tier; the owner's complaint was a folder visible in Explorer and missing in the bar.
- **A drive is a result.** `E:` shows the drive; only Tab makes it the scope. Esc leaves the scope before it closes the window, one step at a time.
- **Similar names only when there is nothing else.** Always allowing typing errors would put noise under every good result and cost a second scan per key.
- **A map of names in memory instead of a graph or split files.** The data folder of the owner's PC showed a 213 MB file written once and a 5.8 MB change file: the size does not cause repeated writing. Reading was the cost, and a map that says which blocks can be skipped (1 byte per item) lowers it without a new file format.
- **VS Code only from its known install places**, never from PATH or the current folder, so a planted `code.cmd` is not started.
- **The changelog is also a web page** (`site/changelog.html`); CLAUDE.md makes both part of every visible change.

## 2026-12-26: system drive off by default; personal and visited folders (SF-32)
- **Decision (owner):** the drive that holds Windows (normally C:) is not indexed by default. From it only the personal folders are indexed: Downloads, Desktop, Documents, Pictures, Music and Videos, each known to Windows by its id, so a moved or redirected folder is found where it is. All six are ticked by default and each can be unticked. The rest of the system drive stays off. Other fixed drives stay on by default. The user can switch C: on in Settings, Indexing; an explicit switch in the drive list always wins over the default.
- **Folders the user stays in (owner):** a folder that the user stays in, in Explorer, and that the index does not know is indexed in the background from then on ("Index folders I open", on by default). Only fixed local folders with history on. Never a drive root, the profile folder itself, the Users folder, the Windows folder, Program Files, ProgramData, AppData, the Recycle Bin, System Volume Information, a hidden or system folder, or what the exclusions leave out. At most 16 folders; the one with the oldest visit goes first. A folder inside a known one adds nothing, and a parent replaces the children it holds. A deleted folder leaves the list. The list is history: it is cleared with the history, turned off with history, and never exported.
- **Reason:** a lighter and faster first index. Most of the system drive is Windows and programs, which nobody searches for by name, and it is usually the largest drive. The folders where people keep their files are still found, and a folder the user works in becomes searchable without a manual setting.
- **Price:** files on C: outside the personal folders are not found until C: is switched on, or until the user stays in their folder once. Desktop and Documents on C: are found, but a PC with only C: finds only its personal folders. An existing user who never set C: explicitly sees C: switched off after the update, and its index is removed as for any drive switched off; the switch brings it back. An import never switches the system drive or the visited-folder switch on or off, and never adds visited folders: those choices stay with this PC.
- **How it is kept:** `index.system_drive` (default false), `index.personal_folders` (six flags, default true), `index.visited_folders` (default true) and `index.visited` (newest first, at most 16) in the settings. A settings file without them gets these defaults. A personal folder or a visited folder is mounted like an extra folder. A folder inside another indexed folder, or inside an indexed drive, is not mounted separately, so nothing is found twice.
- **Background scan:** a visited folder's first scan runs as a check does (low I/O and CPU priority, one per physical disk). A folder root has no NTFS journal in the code (`volumes::provider` uses the journal for drive roots only), so it follows changes with a directory watcher. The engine compares that folder with its index at each start (a background walk that keeps only the differences); it does not rebuild the index. Journal-based following of folders is not done yet.

## 2026-12-26: hidden folders, typing errors, updates of the index (SF-36, SF-37)
- **Hidden folders (owner):** listed by name; what is in them only with `hidden:`, or under "Found in hidden folders" when no other name has the words; abbreviations do not count, because in a large index one nearly always fits. Nothing is left out of the index for being hidden, so no new scan is needed and the switch acts at once.
- **Hidden folders become ordinary once the user is in them**, in Explorer or with Tab.
- **Weak matches do not stop the search for typing errors.** On a real index `rsut projects` matched nine names such as `usersUtils` below a folder "... Projects". Such hits, and abbreviations alone, now let the second pass run.
- **An index built with other rules, or in format 3, stays in use until the new scan is done.** A full scan can take more than an hour on a hard disk. The price: what was excluded while Fynder did not run stays findable until then.
- **Index files of a drive that is off are deleted**, also when they come from an earlier version, but never when the settings file was damaged.

## 2026-12-26: selecting, tags, dragging, update message (SF-38)
- **Shift+Enter opens the folder (owner).** Ctrl+Enter, which did it, took over "open in new window".
- **Selection as in Explorer (owner):** Shift and Ctrl with the arrow keys, Ctrl+Space, and Ctrl or Shift with a click, in every list. In the small windows this replaces what Ctrl+click and Shift+click opened.
- **Another text clears the ticks in the small windows.** Nothing that is out of sight may be copied, moved or deleted. A selection that survives several searches needs a place where it can be seen; that is in the features plan.
- **A folder from the list asks once,** with its whole path. One wrong key could otherwise send many files to the wrong place. A folder chosen in the Windows dialog does not ask again.
- **Tags are kept by Fynder,** in the usage history file, not in the files: writing into them would change their date and does not work for every type. The price: other programs do not see them. Clearing the history keeps them, as it keeps favorites.
- **Own drag source.** Slint can not offer files to other programs, so `shell/drag.rs` runs the drag of Windows with the data object of the shell. The shell leaves out the plain list of paths when the files are in different folders; Fynder adds it, because browsers and mail programs read only that. Moving is left to the target, and Fynder deletes nothing itself.
- **The update message does not take the keyboard** and waits for a full-screen program to end. A message that takes the focus would catch keys meant for something else. "Later" lasts a day, in memory only.
- **A look every four hours** and when Fynder is used after an hour, because a new version was only seen after "Check now" (owner). It is one small file, and still nothing about the user is sent.

## 2026-12-27: undo, renaming many, basket, export (SF-39)
- **Undo of our own,** because Windows gives programs no way to its own undo list. `shell/batch.rs` listens to the file operation of Windows and keeps only top items that are really new in the target folder. What replaced a file or was merged into a folder is left out: taking it back would take away more than was brought.
- **Undo always asks,** and never deletes: copies go to the Recycle Bin, and where there is none, nothing happens. An item stays where it is if its old place is taken, and a copied file that was changed since stays too. Two items of one name that went to the same folder are left out unless both were kept. Ten steps, in memory only.
- **Not undone:** drags (the other program did it) and deletions (the Recycle Bin of Windows has them).
- **Renaming many does not use the file operation of Windows,** but `MoveFileExW` without the flag that replaces files. So it can not overwrite, not even a file that appears at that moment, and items can swap names through a spare name. The price: no administrator prompt for protected folders; that is an error message.
- **All names are checked before the first one changes.** Items in each other can not be renamed together.
- **The basket is the answer to "a selection that survives several searches"** (SF-38): a place where it can be seen. In memory only, up to 5,000 items, looked up by id and then by path, as favorites are.
- **Ctrl+B shows the basket in deep search,** although it opens Places in the small windows: deep search has no Places, and B is easy to keep in mind with Alt+B.
- **CSV with a mark for UTF-8,** or Excel shows wrong letters. Sizes in bytes and dates as 2026-12-27 09:05, so that a program can calculate with them. A name that begins with `=`, `+`, `-` or `@` gets an apostrophe, or the spreadsheet would calculate it; the path has the real name.
- **Deep search opens where it was closed (plan of 2026-12-26).** This replaces "in the middle of the monitor with the pointer".

## 2026-12-27: checkboxes on demand, small menu, hidden items, glass, build output (SF-40, SF-41)
- **Hidden items only after Ctrl+H (owner).** Replaces "Found in hidden folders" and the hidden folder listed by its name (SF-36). A search only says that something was left out.
- **Checkboxes appear with the first selection (owner),** or always with a setting.
- **The action menu never makes the window larger (owner).** It has the main actions and "More…"; a setting shows all.
- **Ctrl+C and Ctrl+X belong to the text while some of it is marked,** otherwise to the row. Both are what the user expects at that moment.
- **The double tap still opens on the second release of Ctrl.** Opening on the press would save the time of a tap, but the program behind would see Ctrl go down and never up.
- **First results do not wait for Explorer.** Its folder is asked on a thread of its own; the bar waits 40 ms at most, the launcher not at all, and the list is completed when the folder is known. Enter waits for that completed list, for a second at most, because its first row may differ.
- **"Bring files here" is a search, not a guess.** It lists what carries the name of the folder and moves only what the user selects, after a question. Proposals for a whole folder ("Tidy up") are in the features plan. Hidden files are never listed.
- **Liquid Glass is a still, blurred picture** taken when the window opens. The live blur of Windows does not work behind the software renderer, and a live copy would cost power all the time. Optional, because it costs 20 to 50 ms at opening.
- **After an update every drive is compared once.** The drives that are done are noted with the version in `index-checked-by.txt`, each only after a scan that succeeded, so an interrupted check or a drive that was away is made up for later.
- **Build folders with ordinary names are closed only beside a project file,** and `Win32` and `ARM64` not at all: they often hold code written by hand.
- **A drive that is off or paused gets no visited folders (owner).**
- **The website is white or dark grey, with blue only for links and the download button.** The docs show every window with a picture; `scripts/screenshots.ps1` draws them all, those for the docs only into `site/img/shots`. Long lists are folded.

## 2026-12-28: 0.5.1 instead of 0.5.0
- **0.5.0 was never published.** Its tag stands on 7556fcf, whose tests failed on GitHub, so the release workflow published nothing. The rule for `v*` tags forbids moving it, and it was not forced: the fixed state has the next number, and the changelog has one section for both.
- **Copying and moving work with full names.** A folder given with short names (`C:\Users\RUNNER~1`) is turned into the long ones that Windows reports, or nothing would be recognized as copied and there would be no undo.

## 2026-12-28: own caption, live glass, dialogs, tidying up, baskets, folder keys
- **Duplicates: the list on screen decides.** Deleting checks against what the visible list was made of (`State::listed`), taken when the question is asked, so no change of the tidy-up in between can take the last copy.
- **Own caption in deep search and settings, not the Windows title bar.** Windows still moves, sizes and snaps them, because it is told by hit testing where the bar and buttons are.
- **Live glass (DWM backdrop) for the big windows, a captured picture for the launcher and the Explorer bar,** which are borderless and have to appear at once.
- **A file in a dialog is marked through UI Automation.** Open and Save are never pressed.
- **Duplicates:** same size first, then content; checked again before deletion; never the last copy; to the Recycle Bin, or for good with Shift.
- **Empty files:** 0 bytes in the index and again on the disk, and once more before deletion. Left out: links, files from the last hour (downloads that run have an empty file with their name) and names that work by being there (`is_a_sign` in `deep/tidy.rs`).
- **Baskets with a name are kept (`baskets.json`); the one without a name is not.**
- **Folder actions are arrow up and Ctrl with Shift twice, not Ctrl+Shift+Right,** because Explorer selects with that.
- **Only a typed kind looks into folders (`lms video:`, `lms *.pdf`), `ext:` and the filter buttons do not.** A button or a chart bar has a number, and a click must show that many files.
- **The label while dragging says what Fynder offers, not what the target does.** A program that takes files only as a copy copies them, even if the label says "Move". Nothing is lost by that.
- **The copy that is started takes the place of one that runs from another path (owner for builds from the source folder; for all copies since 2026-12-29).** It asks the other to quit, waits until it has ended and uses the same data folder: two programs must never write one index. Before that, an installed 0.5.5 only opened a build that was still running, and the update seemed to have failed. The other one stays while it copies, moves or deletes, and says so. Not with `FYNDER_DATA` or a `fynder-data` folder.

## 2026-12-30: deleting in deep search
- **Permanent deletion with Shift held (owner).** The red button deletes empty files and folders at once, as asked for: nothing is lost with them. Anything with content still gets a question, with "Cancel" first, as in Explorer. The launcher and the Explorer bar only know the Recycle Bin.
- **Each item for itself.** The Recycle Bin gets 50 at a time without any window of Windows, and the disk says afterwards what is gone. One that fails is tried once more alone, then named in the result. Windows still warns before it destroys something too large for the Recycle Bin.
- **Duplicates in a folder also show copies outside of it; in a drive they do not.** Somebody who tidies up Downloads wants to know what already lies in its place. A drive can have a million files, and comparing those with everything reads too much.
- **Up to 100,000 items at once,** all that a list of empty files and folders can hold. The limit was 10,000, and the message about it was where nobody saw it.
