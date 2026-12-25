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
- **Ctrl+Enter (owner decision):** always shows the location of the selected row, also when Enter is set to select instead of open.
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
- **Updates by themselves (owner).** Fynder looks a minute after it starts and then once a day, and installs what it finds. One switch turns it off. It is the only thing that goes online by itself.
- **Install for the user by default (owner).** This replaces the installer decision of the same day (Program Files with one administrator prompt). The reason is updates without any question. The price: the turbo scan needs the installation for all users, and the program in the user's folder can be replaced by other programs of that user. An existing copy in Program Files stays there, and Setup never makes a second copy of the other kind.
- **Not `C:\ProgramData`:** every account may create files there (`icacls`: `BUILTIN\Users:(CI)(WD,AD)`), so it is no place for a program.
- **No service with full rights.** A service that installs without asking would have to run all the time with the highest rights and take a file from a user's process. That is a way to take over the computer, and Fynder has no service at all.
- **A separate, short-lived process** does the looking and downloading. The one in the tray never loads the network code, so its memory does not grow, and a fault in that code does not take it down.
- **For all users a click:** Windows asks for permission, and a question that appears by itself would be refused or, worse, accepted by habit. So Fynder downloads, checks and offers "Update now".

