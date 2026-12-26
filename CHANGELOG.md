<p>
  <a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg"><img src="assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Project](README.md) · [Documentation](docs/README.md)

# Changelog

All notable changes to Fynder are recorded in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/); before 1.0 anything may still change.

## [Unreleased]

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

[Unreleased]: https://github.com/rahee554/Fynder/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/rahee554/Fynder/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/rahee554/Fynder/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/rahee554/Fynder/releases/tag/v0.1.0
