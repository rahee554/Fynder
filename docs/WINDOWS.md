<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Windows integration

What the code does, with the file that does it (written at 96756b7, evidence from the live test on GitHub at 21533d9, see [STATUS](STATUS.md)). "Not run" means no Windows run is recorded for that part.

## Files and volumes
- Volumes are found with `GetVolumeInformation` and drive types, including `DRIVE_REMOTE` (`windows-platform/src/fs/volumes.rs`). Drive letters are used as names; the volume GUID is the identity in the index.
- Default: the drive of Windows is not indexed (`Core::wants`, `index.system_drive` false). Its letter comes from `GetWindowsDirectoryW` (`sys::system_drive`). The personal folders are indexed on their own, each from `SHGetKnownFolderPath` (`sys::known_folder`), also when their drive is off (DECISIONS 2026-12-26).
- Folders the user stays in (`launcher-core/src/visited.rs`, `Core::note_visited`) are scanned as background work (`volumes::background`). A folder root uses the directory watcher, not the journal (`volumes::provider` takes the journal for drive roots only), so the engine compares it with the saved index at each start instead of following a stored cursor.
- Normal first index, without admin: a parallel directory walk that reads file ids (`fs/walk.rs`), then live updates from the unprivileged USN journal (`ntfs/journal.rs`: `FSCTL_QUERY_USN_JOURNAL` and reads through `DeviceIoControl`). The journal is not created and the app does not elevate to read it. A journal change gives no name without admin, so the changed record is resolved by file id with the user's rights (DECISIONS).
- Non-NTFS and fallback: the walk plus `ReadDirectoryChangesW` (`fs/watch.rs`, `fs/provider.rs`). Reparse points are not followed, except cloud folders (SF-19 review). Idle wake-ups of 100 ms (walk) and 200 ms (journal) are open (SF-19 M8).
- Turbo scan: one UAC prompt for all drives starts a copy of the exe that reads the MFT (`ntfs/mft.rs`, `ntfs/elevated.rs`). Names pass the access gate before they are stored (`ntfs/gate.rs`). Not run with real elevation.
- Cloud placeholders: the code does not name `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`; whether a walk or preview hydrates them was not checked. Not verified.

## Scanning: disks, priority, memory
- Scans take turns per physical disk (`fs/disk.rs`, used by `Composite::scan`). The disk number comes from `IOCTL_STORAGE_GET_DEVICE_NUMBER`, else the first extent of `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS`, on a handle with no access rights. Per disk one full scan and one check at a time, also on an SSD: a full scan waits only for another full scan, a check waits for both, otherwise by arrival. Only `FILE_DEVICE_DISK` numbers count, so CD-ROMs and mounted images take no permit. Network volumes and volumes whose disk is unknown take none: a share has no local head, and a silent server must not hold others back. The wait ends within about 50 ms of a cancel. The change stream is started after the permit, so a watcher does not overflow while waiting. `scan_folder` and the turbo scan take no permit. A waiting volume shows as scanning with no entries, and applies no live changes until its scan is done.
- A checking scan (`Provider::quiet(true)`): walk threads in `THREAD_MODE_BACKGROUND_BEGIN` (low CPU, I/O and memory priority), a quarter of the cores but 2 to 4. A running check keeps going beside a full scan of the same disk and, at background priority, gives way to it. A provider that wraps `Composite` has to forward `quiet`.
- Memory of a walk apart from the sink: at most `8 + threads + 1` batches of 4096 entries (160 KiB of records and, for names of 32 characters, 256 KiB each; 2 MiB if every name had 255), a 64 KiB list buffer per thread, and the folders not yet listed (56 bytes and the name each). With 32 threads that is about 19 MiB plus the folder queue; a large folder is handed over in parts. Walk threads end with the walk.
- At rest a volume has its engine thread and no other from this code. Journal: a volume handle, two events and a pending read into 1 KiB; the 64 KiB read buffer and the 64 KiB name buffer exist only while changes are read. Watcher: a directory handle, two events and the 64 KiB buffer of the pending read (Windows keeps one of the same size).
- One poll returns a bounded number of changes: up to 4096 distinct files from the journal; about 4096 from a watcher, plus the read or folder that was begun. The rest stays for the next poll, which follows at once.

## Hotkey and input
- winit asks for raw keyboard events by default. Windows then skips the keyboard hook of the same process while its window is in front, so `app/src/main.rs` turns them off (`DeviceEvents::Never`).
- Keys that other programs send are not taken for typing. Only the build feature `live-input`, used by the live test, counts them.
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
- Quick Switch (Ctrl+G) is registered only while a file dialog is in front (`app/src/app.rs`). It navigates the dialog to the Explorer folder (`navigate_dialog`).
- A chosen file (`pick_file`): the dialog goes to its folder, the name is put in the name field and the file is marked in the list through UI Automation (`explorer/pick.rs`). A file that the dialog does not list stays in the field. A file is marked only if it is certain which one it is: the list must be that of the new folder, and no other file there may be shown under the same name (`Report.pdf` and `Report.docx` when extensions are hidden). It ends as soon as the user types in the name field. Fynder never presses Open or Save.
- Ctrl held and the same Shift tapped twice (`input/state.rs`, `CtrlDoubleShift`; `hotkeys.folder_menu`) opens the menu of the folder in front, in Explorer or on the desktop. Not Ctrl+Shift+Right, because Explorer selects with it.
- Dragging: a small label below the pointer says what the drop will do (`shell/drag_label.rs`); `general.dragging` sets the default, the right button lets Windows ask.
-  Live tested in new, old and save dialogs; dialogs with an old template are left alone.
- Compatibility matrix for custom dialogs and elevated Explorer windows: not written.

## Frame of the big windows
- Deep search and settings have no Windows title bar (`input/frame.rs`): the client area covers it, the window draws the three buttons, and `WM_NCHITTEST` reports caption, buttons and top edge, so Windows still does moving, sizing, double click, the window menu and snap layouts. Maximized, one row of pixels stays free at an edge with a taskbar that hides itself, or it could not come back.
- Liquid Glass there uses the DWM backdrop (`DWMWA_SYSTEMBACKDROP_TYPE`, Windows 11 22H2 or newer; `frame::dress`). Where that call fails there is no glass. The launcher and the Explorer bar use a captured picture (`input/glass.rs`).

## Actions and shell
- Open and run: `ShellExecuteExW` (`shell/actions.rs`). Paths and verbs are passed as typed arguments.
- Recycle Bin: `IFileOperation` (`shell/sink.rs`, `shell/actions.rs`, many at once in `shell/remove.rs`), after a confirmation in the window. Permanent deletion does not use it.
- Windows context menu: `IContextMenu` with `TrackPopupMenuEx` (`shell/context_menu.rs`).
- Icons and thumbnails: `IShellItemImageFactory` (`shell/icons.rs`, `shell/preview.rs`). Icons do not read remote paths (commit 81da7a7). Thumbnails run in this process, so image codecs parse the file (SF-16 L8).
- Administrator actions and system folder: system folder from the Windows API, not `%SystemRoot%`, per commit 81da7a7 (not re-reviewed).

## Not verified on Windows
- Explorer restart, Explorer tabs of Windows 11, elevated windows, full-screen exclusion, DPI scaling and several monitors, other keyboard layouts, screen readers, IME (docs/UI.md).
- Journal reset and wrap handling, and drives that disconnect during a scan.
- The installer on Windows 10 and 11 and as a standard user (the checklist in docs/PACKAGING.md). On Windows Server it is tested.
