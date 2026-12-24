<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg">
  <img src="assets/brand/logo.svg" alt="Fynder logo" width="96">
</picture>

# Fynder

Fynder is a fast, lightweight file search and launcher for Windows, written in Rust with the Slint UI toolkit.

> **Status: pre-release.** The repository currently holds a development starter that runs a scoped search over synthetic data. The features below are planned, not finished. Track progress in [docs/TASKS.md](docs/TASKS.md). There is no released build yet, and no performance numbers have been measured.

## What it does (planned)

- **Search:** file and folder names on local NTFS drives, from a per-drive index that is kept up to date. Scope to a drive, a folder or a file type. Matching is case-insensitive and supports prefix, substring and fuzzy forms. Results are ranked with usage history.
- **Launch:** installed apps from the Start Menu, aliases, web keyword searches, a safe calculator, and custom commands that run only when you confirm.
- **Explorer:** type to search in a file list, and switch between the active Explorer folder and Open/Save dialogs (Quick Switch).
- **Deep search:** a separate window with sortable columns, filters, multi-select and previews on demand.
- **Desktop:** tray icon, one instance per user, optional start with Windows, and an optional small search widget.

### Search syntax (planned)

| Example | Meaning |
|---|---|
| `report` | Names containing "report", on all indexed drives |
| `E: report` | Only drive E |
| `E:\Projects report` | Only the folder `E:\Projects` and its subfolders |
| `"E:\My Projects" report` | Quoted path that contains spaces |
| `folder: report` | Folders only |
| `file: report` | Files only |
| `ext:rs;toml` | Files with the listed extensions |
| `*.pdf` | Wildcard name match |
| `-temp` | Exclude names that contain "temp" |
| `size:>100MB` | Size filter |
| `modified:7d` | Modified within the last 7 days |

The full grammar is in [docs/SEARCH.md](docs/SEARCH.md).

### Default shortcuts (planned)

| Action | Shortcut |
|---|---|
| Open the launcher | Double-tap Ctrl |
| Search inside an Explorer file list | Type (no key needed) |
| Open the selected result | Enter |
| Show the result in its folder | Ctrl+Enter |
| Show actions for the result | Right or Ctrl+O |
| Preview | Alt+P |
| Select or open result 1 to 9 | Ctrl+1 to Ctrl+9 |
| Quick Switch (Explorer and dialogs) | Ctrl+G |
| Close | Esc |

These are targets. Shortcuts become configurable once settings exist.

## Build and run from source

Requirements:

- Windows 10 22H2 or Windows 11, x64.
- Rust stable with the MSVC target (`rustup default stable-x86_64-pc-windows-msvc`).
- Visual Studio Build Tools with the "Desktop development with C++" workload.
- Git.

```sh
git clone https://github.com/rahee554/Fynder.git
cd Fynder
cargo run --release -p fynder
```

The package is currently still named `swiftfind` in this branch. It will be renamed to `fynder` before release. Until then, use `cargo run --release -p swiftfind`.

## Architecture

Fynder is one per-user process with a native UI thread and a bounded worker pool. It has no network listener and no always-on service. The index is stored per volume as an immutable snapshot plus a small in-memory delta. The design is described in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

| Crate | Role |
|---|---|
| `search-core` | Query parser, matching, ranking and usage history. Pure logic, no I/O. |
| `index-engine` | Per-volume file name index: storage, snapshots and reconciliation. |
| `windows-platform` | All Windows API code: NTFS, file system, input, Explorer and Shell. |
| `launcher-core` | Settings, commands, web keywords, calculator and history persistence. |
| `app` (package `swiftfind`, planned `fynder`) | Slint user interface and application state. |
| `bench` | Benchmark harness. |

## Privacy

- Fynder is local only. It has no account and no telemetry. Its index, settings and history are stored in your per-user data folder. This is the design; the code is still being written.
- The planned keyboard hook observes Ctrl press and release to detect double Ctrl. It does not store, log or send keystrokes. A low-level hook receives all keyboard events while it is installed, so it can see them. Fynder only reads typed text, and only swallows a key, when type-to-search is active in an Explorer file list or file dialog. Nothing else is read.
- Fynder does not inject code into other processes and does not read the clipboard.

See [docs/SECURITY.md](docs/SECURITY.md) and [docs/WINDOWS.md](docs/WINDOWS.md).

## Roadmap

The roadmap and the status of each task are in [docs/TASKS.md](docs/TASKS.md).

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before you open a pull request. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md). To report a security issue, see [SECURITY.md](SECURITY.md).

## Licence

Fynder is released under the MIT licence. See [LICENSE](LICENSE).

The user interface uses [Slint](https://slint.dev), which is used under its Royalty-free licence. That licence requires attribution.

Fynder is an independent project. It is not affiliated with, endorsed by or connected to Listary or voidtools.
