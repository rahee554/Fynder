<p>
  <a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg"><img src="assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Project](README.md) · [Documentation](docs/README.md)

# Changelog

All notable changes to Fynder are recorded in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/); before 1.0 anything may still change.

## [Unreleased]

## [0.5.7] - 2026-12-30

### Added

- **Look in one folder.** Choose under "In" (Alt+L) where deep search looks: Downloads, Desktop, Documents, a favorite folder, a drive or any other folder. Searching, duplicates, empty files and the chart are then only about that folder.
- **What is in this folder and also elsewhere.** Choose a folder such as Downloads and click "Find duplicates". Fynder shows which of its files are also somewhere else on the PC, and where. Alt+A ticks only those in the folder, so the others stay where they belong. "Find duplicates" is also in the actions of a folder.
- **Delete permanently.** Hold Shift in deep search and the delete button turns red and says "Delete permanently". Shift+Delete does the same. Empty files and folders go at once. For everything else Fynder asks first, because there is no way back.
- **Empty files and folders in one list.** One button in deep search finds both. "Tidy up" (Alt+O) still lists only files or only folders, if you prefer.
- **See how deleting goes.** A small bar in deep search shows how many are done, with a button to stop. Afterwards you read what was deleted, and what stayed and why, for example because another program uses it.

### Changed

- **Downloads have the version in their name**, such as `fynder-setup-v0.5.7.exe`. A Fynder that is installed goes on updating itself as before.

### Fixed

- **Nothing happened when many items were deleted.** With more than 10,000 ticked, Fynder did not delete and did not say so. A list of empty files and folders can now be deleted as a whole.
- **One item no longer stops the others.** If one item could not go to the Recycle Bin, such as one on a USB stick, none of them went. Now only that one stays.

## [0.5.6] - 2026-12-30

### Added

- **Find duplicates with one click.** Deep search has a button for it, also when you have typed nothing. Alt+D does the same.
- **Empty files.** "Tidy up" (Alt+O) finds files of 0 bytes. Tick all with Alt+A, and Delete moves them to the Recycle Bin. Files that are empty on purpose stay out of the list, such as `.gitkeep`, `__init__.py`, lock files and downloads that are still running.

### Fixed

- **Icon and name are back in deep search.** They went away with the title bar. Now they are at the upper left, as in the settings.
- **The Fynder you start is the one you get.** If another copy was running from a different folder, such as a portable one, starting the installed Fynder only opened that other copy, so an update seemed to do nothing. Now the running copy closes and the one you started goes on with the same index, settings and history. A running copy or move is not cut off.

## [0.5.5] - 2026-12-29

### Added

- **Actions for the folder you are in.** Press arrow up in the Explorer bar, or in the launcher when it was opened over a folder. Type `terminal`, `code` or `copy path` first and arrow up offers just that, with the badge "This folder". A small hint beside the search field says when it fits. Names of your own actions work too.
- **Ctrl and twice Shift: the menu of the open folder.** Hold Ctrl and tap Shift twice in Explorer or on the desktop. The actions of the open folder appear at once: terminal, VS Code if it is installed, copy path and the others. A switch in Settings > General turns it off.
- **Baskets with names.** Name a basket and Fynder keeps it, also after it was closed: one for each project or trip. Up to 20 of them are in the list beside the basket button (Ctrl+Shift+B). The basket without a name works as before.
- **Find duplicate files.** "Tidy up" in deep search (Alt+O) compares what you searched and lists files with the same content together. Without a search it takes all files from 1 MB on, except those of Windows and programs. Alt+A ticks all but one of each. They go to the Recycle Bin, and Fynder never takes the last copy. The same list finds empty folders, files over 100 MB and what has not changed for two years.
- **What is in a folder.** Alt+I in deep search shows a chart beside the list: how much space each type takes, such as PDF or MP4, and which folders are the largest. Click a bar to see only those files. In the actions of a folder it is called "What is in here".
- **Bring what you found to one folder.** Search for something, press Alt+F and choose the folder where it belongs. What is already in that folder disappears from the list, so only the files that are still elsewhere remain. Select them and press Alt+M to move them there.
- **Search inside a folder by its name.** `lms app.css` finds `app.css` in the folder `lms` and below it. `lms video:` lists all videos in there. Write `lms\app.css` to look nowhere else.
- **Why is a file not found?** Type or paste its path. If the file is there but not in the results, Fynder says why: its drive is off, its folder is left out, or it has not been read yet. A button takes you to the setting or reads the folder again.
- **F5 reads the folder again.** In deep search, F5 compares the folder or drive you are searching with the disk and corrects the index. If you search everywhere, it does that for the folder of the selected file.
- **Numbers on the filter buttons.** Deep search shows how many results are pictures, documents, videos and so on before you click.
- **Choose what is in the menu.** Settings > Appearance lists all actions. Tick the ones you want to see at once and put them in your order. The others stay under "More…".
- **Move or copy by dragging.** A small label below the pointer says what will happen and which key changes it: "Copy, Hold Shift to move" or "Move, Hold Ctrl to copy". Settings > Appearance has the usual one: as Windows does it, always copy, or always move. Drag with the right button and Windows asks.

### Changed

- **No title bar any more.** Deep search and the settings reach up to the edge of the window, in the colours of your theme. The buttons to minimize, maximize and close are part of it. Drag the top to move the window; double click, right click and the snap layouts of Windows work as before.
- **More glass.** With Liquid Glass, deep search and the settings let a little of what is behind them through, live and blurred (Windows 11 22H2 or newer). In the launcher and the Explorer bar shapes behind the window are a little clearer, and light falls on the edge. Text stays as readable as before.
- **Hidden items are marked.** When you show hidden items, they are paler and have a small crossed-out eye, so you see which ones they are.
- **More in the menu of a drive.** It has "Open in VS Code" too, if that is installed, and your own actions for folders.

### Fixed

- **Files are selected in open and save dialogs.** Enter on a result went to its folder, but the file was not selected there and sometimes its name was gone. Now the file is marked in the list and its name is filled in. Press Enter once more to open it.
- **Old preview.** The preview in deep search no longer shows the last file when the list is empty.
- **Basket that says 1 and shows nothing.** If a file from the basket was deleted or its drive is gone, deep search says so instead of showing an empty list.
- **Alt and a letter.** If a key with Alt has nothing to do at that moment, its letter no longer ends up in the search field.

## [0.5.1] - 2026-12-28

### Added

- **Bring files to a folder.** A folder's files are scattered over Downloads, the Desktop and other drives? Choose "Bring files here…" in the actions of the folder. Deep search opens with its name and lists what lies elsewhere. Select what belongs there and press Alt+M: after a question it moves to the folder. Hidden files and what is already in the folder are not listed, and Ctrl+Z takes it back.
- **Liquid Glass.** A fourth choice for the theme in Settings > Appearance. The launcher and the Explorer bar look like frosted glass over what is behind them, light or dark as Windows is. Fynder follows Windows as before unless you choose it. The windows open a moment later with it.
- **Hold Ctrl to see the keys.** As soon as you press Ctrl, the launcher and the Explorer bar show what goes with it: C copies the file, X cuts it, Space selects, H shows hidden items, F opens the full window. Let go and it is gone. If you marked text in the search field, C and X work on the text.
- **Buttons in the Explorer bar.** The full window and the settings are in the bottom corner of the bar, and on Ctrl+F and Ctrl+comma, as in the launcher.
- **A look at your index after an update.** After Fynder installed a new version, it compares every index with the drive once, in the background, and corrects what differs. If the new version has other rules for the index, the index is built again. You can search in the old one meanwhile.
- **Rename many at once.** In deep search, select several files or folders and press F2. Replace text in the names, number them (`Trip ###` gives Trip 001, Trip 002), or change the letter case. You see every new name before anything happens, extensions stay, and no other file is ever overwritten.
- **Undo.** Ctrl+Z in the list of deep search takes back the last copy, move or new name, up to ten steps, also what you did in the launcher or the Explorer bar. Fynder says what it will do and asks first. Copies go to the Recycle Bin. What replaced another file or went into a folder that was already there can not be taken back.
- **Basket.** Collect files from several searches, then work on all of them together. Alt+B in deep search puts the selection in the basket or takes it out, and Ctrl+B shows only what is in it. The basket is empty again when Fynder closes.
- **Export the list.** Alt+E in deep search saves the results as a table for Excel (CSV) or their paths as text, or copies them as a table. With a selection, only the selected rows.
- **A message about taken shortcuts.** If another program already uses a shortcut that you set, Fynder says so once when it starts.

### Changed

- **Checkboxes only when you need them.** Lists open without boxes. They appear with the first selection (Ctrl+Space, Shift with an arrow key, or Ctrl and a click) and go with it. Settings > Appearance has the switch "Always show checkboxes".
- **A small action menu.** The menu shows the main actions in a compact card inside the window, and the others under "More…". The window keeps its size. "All actions in the menu" in Settings > Appearance lists everything at once.
- **Hidden items stay out until you ask.** Hidden files and what is in hidden folders no longer appear by themselves below the results, and a hidden folder is not listed by its name either. If something was left out, a small eye appears: click it or press Ctrl+H to see it, in every search window. `hidden:` still searches only there.
- **Build output is not indexed.** The rules of "Skip clutter" know the tools of more than 30 programming languages now, among them JavaScript, Python, Rust, PHP with Laravel, Java, Kotlin, C#, C and C++, Go, Ruby, Swift and Dart, and of Unity, Unreal and Godot. Compiled files are left out too, such as `.pyc`, `.class` and `.o`. A folder called `dist` or `build` is only left out beside the project file it belongs to. The index is built again once for this.
- **A drive that is off stays off.** If you switched a drive off or paused it, opening a folder there in Explorer no longer adds that folder to the index.
- **Results come sooner.** In the Explorer bar the first results no longer wait for Explorer to name its folder, and Fynder stays ready longer between two searches.
- **Ticks come along.** What you ticked in the launcher stays selected when you go on in deep search with Ctrl+F. Without a search text it goes into the basket.
- **Deep search opens as you left it.** It keeps its place, size and columns, also after Fynder was closed. Before, it opened in the middle of the screen.
- **Docs with pictures.** The documentation on the website is shorter, sorted by what you want to do, and shows each window. The website is plainer.

### Fixed

- **Empty search bar.** The Explorer bar no longer opens as a tall, empty box with the text of the last search, and it takes its new size together with the results.

## [0.4.0] - 2026-12-27

### Added

- **Tick what you want.** Every file and folder in a list has a box in front: in the launcher, in the Explorer bar and in deep search. The keys work as in Explorer: Shift and the arrow keys select a range, Ctrl and the arrow keys move without changing the selection, and Ctrl+Space ticks or unticks a row. Ctrl+A takes everything: in the small windows once something is ticked, in deep search once you are in the list. Then open, copy, move, tag or delete all of them at once.
- **Drag into any program.** Drag a result from any of the lists into another program: a folder in Explorer, the desktop, a mail or a page in the browser. If it is ticked, all ticked ones go with it. The other program decides what a drop does, as with a drag from Explorer.
- **Copy to and move to a folder.** Search on all drives, tick what you want, and send it to one folder: "Copy to" (Alt+C) or "Move to" (Alt+M). The last six folders you used are offered, or you choose one. Windows shows the progress and asks if a file is already there. Clearing the history forgets the folders.
- **Tags.** Give files and folders tags of your own, one or many at a time (Alt+T). `tag:work` finds everything with that tag on every indexed drive, in every search window, together with other words and filters. Deep search also has a list of your tags (Alt+G). Your files are not changed: the tags are kept by Fynder.
- **A message when an update is ready.** Fynder says so in the corner of the screen, with "Update now", "What's new" and "Later". It does not take the keyboard and waits while a full-screen program is in front. "Later" is good for a day.

### Changed

- **Shift+Enter opens the folder.** Shift+Enter shows a result in its folder, in every list. Ctrl+Enter, which did that before, now opens a folder in a new window. On a file it opens the file.
- **Ctrl+click and Shift+click select.** In the launcher and the Explorer bar they tick files and folders, as in Explorer. Opening a folder in a new window and showing a result in its folder stay on Ctrl+Enter, Shift+Enter and in the actions.
- **Updates are found sooner.** Fynder looks for a new version about every four hours instead of once a day, and when you open the launcher and the last look was over an hour ago. The switch in Settings > About still turns it off.

## [0.3.0] - 2026-12-26

### Added

- **Drives.** Typing a drive (`E:`) shows the drive itself first, with a drive icon and its free space. Enter opens it. Tab searches inside it: the search field then names the drive ("Data (E:)") with its icon. Results from the other drives follow under "Everywhere else".
- **Esc steps back.** First it clears the text, then it leaves the drive or folder you search in, and only then it closes the window. In the Explorer bar too, Esc leaves a drive or folder chosen with Tab before it closes the bar.
- **More filter names.** `image:` finds pictures, as `pic:` does; also `images:`, `img:`, `photo:`, `videos:`, `music:`, `document:`, `documents:` and `docs:`. A filter with nothing behind it, such as `video:`, lists the newest files first.
- **Actions for folders.** Open in new window (Shift+Enter), Open in VS Code (only if VS Code is installed; for text and code files too), Open terminal here (Ctrl+T), Copy path (Ctrl+Shift+C), Rename (F2). A right click on a result shows them all.
- **Commands in a folder.** Commands work in the folder you search in: Tab into a folder, type `cmd`, `terminal`, `powershell` or `mkdir name`, press Enter.
- **Typing errors.** When no name has all your words, Fynder looks for names with one wrong, missing, extra or swapped letter, or with only some of the words. `rsut projects` finds Rust Projects. They are listed under "Similar names", apps too.
- **Hidden files on request.** `hidden:` searches only hidden files and what is inside hidden folders.
- **Personal folders.** Downloads, Desktop, Documents, Pictures, Music and Videos are indexed on their own, wherever Windows keeps them, also if their drive is off. Each has a switch in Settings > Indexing.
- **Folders you open.** Folders you stay in while browsing with Explorer are indexed in the background if they are not in the index yet: up to 16, on built-in drives, never Windows, program or hidden folders. Settings > Indexing lists them and has the switch "Index folders I open". It is off while the history is off.
- **Folders outside the index.** In a folder on a built-in drive that is not indexed, the Explorer bar still finds the files you see: it reads that one folder directly.
- **Search by date.** Deep search has a "Modified" filter (Ctrl+M): the last 24 hours, 7 days, 30 days or year.
- **A fuller About page.** It shows What's new, the size of the index, memory in use, the time of a typical search, and credits.
- **Changelog online.** This changelog is also a page on the website.

### Changed

- **Drive C: is off.** Drive C: is no longer indexed by default, only the personal folders on it. The first index is faster and smaller. Settings > Indexing turns C: on, and an earlier choice of yours stays. Whoever has not touched the switch for C: gets this with the update, and the old index of C: is deleted. When nothing is found, Fynder says which drive it does not search.
- **Skip clutter.** Folders full of generated files, such as `node_modules`, `.git`, `__pycache__` or the `target` folder of a Rust project, are found by their name, but what is in them is not indexed. In program folders, libraries such as DLL files are left out. A folder of your own that only happens to be called `target` or `bin` is indexed as before. Settings > Indexing turns this off.
- **Hidden folders.** They appear by their name, but what is inside them no longer mixes with other results. If no other name has your words, it is shown under "Found in hidden folders". Inside a hidden folder that you opened, search works as anywhere else. Settings > Search > "Always show hidden and system files" lists everything.
- **Faster while you type.** A small map of the names in memory lets Fynder skip most of the index. The bar shows what is in the open folder first and adds the other places when they are ready.
- **One new scan.** After this update each drive is read once more in the background, because the index holds less now. Search works with the old index until the new one is ready.
- **Video and picture types.** `video:` no longer lists `.ts` files, which are mostly TypeScript. `pic:` includes CorelDRAW `.cdr` files.

### Fixed

- **The right folder first.** A folder or file with all the words of the search in its name comes before names that have only one of them and lie in a folder with the other. `Rust Projects` finds the folder Rust Projects first.
- **The open folder first.** When you type in Explorer, items directly in the open folder come before items deeper down.
- **About page in dark contrast.** The version under the Slint logo was black on black in a dark contrast theme.

## [0.2.0] - 2026-12-25

Fynder now updates itself. Whoever has 0.1.0 installs this version by hand once; later versions come by themselves.

### Added

- Chinese names are found by their Pinyin: `beijing`, `bj` and `beij` find 北京.
- An editor for your own search filters, such as `src:` for `rs;toml`, in Settings > Search.
- Places (Ctrl+B): favorite folders, drives with their free space, and recent folders in one list. Enter takes the Explorer window or file dialog there, Tab searches in it, and a letter picks a drive.
- Ctrl+D adds a result to the favorites or removes it. Alt+Up and Alt+Down change their order.
- Fynder updates itself: once a day it asks the project's website for a new version, downloads and checks it, and installs it. Settings > About turns that off. A copy for all users offers "Update now", because Windows asks for permission.

### Changed

- Setup installs for you, into `%LOCALAPPDATA%\Programs\Fynder`, without an administrator prompt. "For all users" in its first dialog installs to `C:\Program Files\Fynder`, which the turbo scan needs. A copy that is already there stays there.

### Fixed

- Deep search: the button of a filter with one letter, such as `c:`, filters instead of doing nothing, and the chosen filter stays when another one is removed.
- A file icon that Windows does not give at the first try is asked for again.

## [0.1.0] - 2026-12-25

The first public version. It is a preview: the main features work, and reports from real machines are welcome.

### Search

- Launcher with two taps of Ctrl: files, folders, apps, commands, web searches, sums and units in one list.
- Type in a File Explorer window, on the desktop or in an open or save dialog, and results appear in the corner of that window: this folder first, then this drive, then all others.
- Deep search window with a sortable table, filters, preview, multiple selection and saved searches.
- First letters (`qrep` for “Quarterly report”), a left out letter, phrases, exclusions, `ext:`, `size:`, `modified:`, file kinds, a drive or a folder as the scope.
- Files you opened and folders you visited rank higher. One switch turns that off and clears it.

### Working with results

- Enter opens, Ctrl+Enter shows the file in its folder, Ctrl+1 to 9 opens a result directly.
- Actions: open with, copy file or path, rename, terminal here, recycle, run as administrator, properties, the Windows menu, and your own commands.
- Quick Switch: Ctrl+G takes an open or save dialog to the folder that is open in Explorer.
- Preview of pictures, text files and folder contents.

### Index

- Every drive is indexed once, without administrator rights. After that Fynder follows the changes from the NTFS change journal; drives without a journal are compared with the index at the start.
- Optional faster first index that asks for administrator rights once. No service is installed.
- NTFS, exFAT and FAT drives, folders you choose and network shares; exclusions by path or name.

### Program

- Light and dark theme, Windows contrast themes, accent colour, text size, any monitor scale.
- Tray icon with menu, settings window, optional desktop search box, start with Windows.
- Installer for `C:\Program Files\Fynder` with start with Windows, shortcuts and an uninstaller, and a portable zip.
- No account, no telemetry, no network access of its own.

### Known limits

- The files are not code signed, so Windows SmartScreen may ask before the first start.
- Only File Explorer and the standard file dialogs are supported, not other file managers.
- The interface is in English only.
- What is still missing compared with similar programs is listed in [docs/PARITY.md](https://github.com/rahee554/Fynder/blob/main/docs/PARITY.md).

[Unreleased]: https://github.com/rahee554/Fynder/compare/v0.5.7...HEAD
[0.5.7]: https://github.com/rahee554/Fynder/compare/v0.5.6...v0.5.7
[0.5.6]: https://github.com/rahee554/Fynder/compare/v0.5.5...v0.5.6
[0.5.5]: https://github.com/rahee554/Fynder/compare/v0.5.1...v0.5.5
[0.5.1]: https://github.com/rahee554/Fynder/compare/v0.4.0...v0.5.1
[0.4.0]: https://github.com/rahee554/Fynder/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/rahee554/Fynder/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/rahee554/Fynder/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/rahee554/Fynder/releases/tag/v0.1.0
