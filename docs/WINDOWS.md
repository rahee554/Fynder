<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Windows integration

What the code does at 96756b7, with the file that does it. "Not run" means no Windows run is recorded for that part.

## Files and volumes
- Volumes are found with `GetVolumeInformation` and drive types, including `DRIVE_REMOTE` (`windows-platform/src/fs/volumes.rs`). Drive letters are used as names; the volume GUID is the identity in the index.
- Normal first index, without admin: a parallel directory walk that reads file ids (`fs/walk.rs`), then live updates from the unprivileged USN journal (`ntfs/journal.rs`: `FSCTL_QUERY_USN_JOURNAL` and reads through `DeviceIoControl`). The journal is not created and the app does not elevate to read it. A journal change gives no name without admin, so the changed record is resolved by file id with the user's rights (DECISIONS).
- Non-NTFS and fallback: the walk plus `ReadDirectoryChangesW` (`fs/watch.rs`, `fs/provider.rs`). Reparse points are not followed, except cloud folders (SF-19 review). Idle wake-ups of 100 ms (walk) and 200 ms (journal) are open (SF-19 M8).
- Turbo scan: one UAC prompt for all drives starts a copy of the exe that reads the MFT (`ntfs/mft.rs`, `ntfs/elevated.rs`). Names pass the access gate before they are stored (`ntfs/gate.rs`). Not run with real elevation.
- Cloud placeholders: the code does not name `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`; whether a walk or preview hydrates them was not checked. Not verified.

## Hotkey and input
- Double Ctrl is the default activation. The state machine (`input/state.rs`, `DoubleCtrl::new(350)`) counts two clean taps within 350 ms; repeats, combinations and long holds do not count (tested in `input/state.rs`).
- A low-level keyboard hook (`SetWindowsHookExW` in `input/service.rs`) observes keys and does not block them, except in type-to-search where the key starts the search (see below).
- Fallback chord and all shortcuts are configurable (settings, `hotkey_taken`).
- Full-screen exclusion: `disable_in_fullscreen` checks the foreground window (`app/src/app.rs`). Not run.
- Single instance per user: a named mutex (`CreateMutexW`, `input/instance.rs`).
- Tray: `Shell_NotifyIcon` (`input/tray.rs`); the icon returns after Explorer restarts through the `TaskbarCreated` message (`input/service.rs`). Not run on a real restart.
- Start with Windows: a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` set by `set_autostart` (`input/window.rs`) and by the installer.

## Explorer
- Explorer folder: read through the shell windows COM interface (`explorer/shell_windows.rs`).
- Focus and caret: `GetGUIThreadInfo` and window class names (`explorer/focus.rs`). The code states it uses no COM and no UI Automation for focus.
- Type-to-search is started only when a file list, the desktop or a standard file dialog has focus (DECISIONS, `input/hook.rs`, `input/state.rs`). Text typed elsewhere is not read into a buffer. The key that starts the search is swallowed; other keys are not.
- Standard dialogs are found by their window class (`#32770`) and read through their controls (`explorer/dialogs.rs`, `is_file_dialog`).
- Quick Switch (Ctrl+G) is registered only while a file dialog is in front (`app/src/app.rs`). It navigates the dialog to the Explorer folder (`navigate_dialog`) and can select a file name (`pick_file`). Confirmation buttons are not pressed by the code read; not verified on dialogs.
- Compatibility matrix for custom dialogs and elevated Explorer windows: not written.

## Actions and shell
- Open and run: `ShellExecuteExW` (`shell/actions.rs`). Paths and verbs are passed as typed arguments.
- Recycle Bin: `IFileOperation` (`shell/recycle_sink.rs`, `shell/actions.rs`), after a confirmation in the window.
- Windows context menu: `IContextMenu` with `TrackPopupMenuEx` (`shell/context_menu.rs`).
- Icons and thumbnails: `IShellItemImageFactory` (`shell/icons.rs`, `shell/preview.rs`). Icons do not read remote paths (commit 81da7a7). Thumbnails run in this process, so image codecs parse the file (SF-16 L8).
- Administrator actions and system folder: system folder from the Windows API, not `%SystemRoot%`, per commit 81da7a7 (not re-reviewed).

## Not verified on Windows
- Hook and tray behaviour in a real session, Explorer restart, full-screen exclusion, Quick Switch in real dialogs, DPI scaling, screen readers, IME (docs/UI.md).
- Journal reset and wrap handling, and drives that disconnect during a scan.
- Installer behaviour (docs/PACKAGING.md checklist not run).
