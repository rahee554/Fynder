<p>
  <a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg"><img src="assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Project](README.md) · [Documentation](docs/README.md)

# Changelog

All notable changes to Fynder are recorded in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/); before 1.0 anything may still change.

## [Unreleased]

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

[Unreleased]: https://github.com/rahee554/Fynder/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/rahee554/Fynder/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/rahee554/Fynder/releases/tag/v0.1.0
