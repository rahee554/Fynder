<p align="center">
  <a href="https://rahee554.github.io/Fynder/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg">
      <img src="assets/brand/logo.svg" alt="Fynder" width="288" height="60">
    </picture>
  </a>
</p>

<p align="center">File search and launcher for Windows. Type a few letters, open the file.</p>

<p align="center">
  <a href="https://github.com/rahee554/Fynder/actions/workflows/ci.yml"><img src="https://github.com/rahee554/Fynder/actions/workflows/ci.yml/badge.svg" alt="CI status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-3b6ef5" alt="Licence: MIT"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-1.93%2B-3b6ef5" alt="Rust 1.93 or newer"></a>
</p>

<p align="center">
  <a href="https://rahee554.github.io/Fynder/">Website</a> ·
  <a href="https://rahee554.github.io/Fynder/docs.html">User guide</a> ·
  <a href="docs/README.md">Design documents</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/explorer-dark.png">
    <img src="assets/screenshots/explorer-light.png" alt="A file manager window. In its bottom-right corner the Fynder bar lists matches for the typed letters, in sections from near to far." width="860">
  </picture>
</p>

<p align="center"><sub>All pictures show the real interface with made-up files. The window behind the search bar is a drawing.</sub></p>

> [!NOTE]
> Fynder is **pre-release**. There is no download yet; the first version will appear under [Releases](https://github.com/rahee554/Fynder/releases). You can [build it from source](#build-from-source) today and should expect gaps. See [Status](#status).

## Features

- **Type in Explorer.** Click into a folder and type. Results open in the corner of that window: this folder first, then this drive, then the others. It works on the desktop and in standard open and save dialogs too.
- **Launcher.** Tap Ctrl twice, anywhere. Files, folders, apps, commands, web searches and sums share one list. Before you type, it shows favorites, recent files, recent folders and apps.
- **Quick Switch.** Ctrl+G moves an open or save dialog to the folder you have open in Explorer.
- **Actions.** Open with, show in folder, copy the path, open a terminal, rename, favorites, the Windows menu, your own programs. Delete means the Recycle Bin, after a question.
- **An index that keeps up.** Fynder follows the NTFS change journal, without administrator rights and without a service.
- **Native.** Rust and [Slint](https://slint.dev). No browser engine, no account, no telemetry.

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/launcher-dark.png">
        <img src="assets/screenshots/launcher-light.png" alt="The launcher with results for report, matching letters in colour">
      </picture>
      <br><sub>The launcher</sub>
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/launcher-actions-dark.png">
        <img src="assets/screenshots/launcher-actions-light.png" alt="The list of actions beside the results">
      </picture>
      <br><sub>Actions for a result</sub>
    </td>
  </tr>
  <tr>
    <td>
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/launcher-preview-dark.png">
        <img src="assets/screenshots/launcher-preview-light.png" alt="A document preview beside the results">
      </picture>
      <br><sub>Preview with Alt+P</sub>
    </td>
    <td>
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/deep-search-dark.png">
        <img src="assets/screenshots/deep-search-light.png" alt="The deep search window with filters, a table and a preview pane">
      </picture>
      <br><sub>Deep search (in progress: drawn, not yet connected)</sub>
    </td>
  </tr>
</table>

[More features and pictures](https://rahee554.github.io/Fynder/features.html)

## Status

| | |
|---|---|
| In the code | Launcher, Explorer bar, Quick Switch, index with live updates, search syntax, history and favorites, apps, commands, web keywords, calculator, actions, previews, settings window, optional turbo scan, tray icon, desktop search box |
| In progress | The deep search window is drawn but not connected |
| Before the first release | Tests on more machines and with screen readers, security review, installer tests. The files are not code signed yet |
| Later | ARM64 |

Tasks are tracked in [docs/TASKS.md](docs/TASKS.md).

## Search syntax

| Type | To get |
|---|---|
| `budget 2025` | Names that contain both, in any order |
| `qrep` | “Quarterly report”: first letters of words are enough |
| `"exact phrase"` | This text, spaces included |
| `-draft` | Leave out names with this word |
| `*.pdf`, `img_??.jpg` | Wildcards |
| `E: report` | Only drive E |
| `"D:\My Work" invoice` | Only this folder and everything below it |
| `folder:` `file:` `doc:` `pic:` `video:` `audio:` `app:` | A kind of thing |
| `recent:` `fav:` | What you opened lately, your favorites |
| `ext:rs;toml` | These extensions |
| `size:>100mb`, `size:1mb..5mb` | Size |
| `modified:7d`, `modified:today`, `modified:2026-07` | Date of the last change |

Everything combines: `E: doc: report modified:month -draft`. The [full reference](https://rahee554.github.io/Fynder/docs.html#syntax) also lists the commands (`lock`, `terminal`, `mkdir name`) and web keywords (`wiki fjord`, `gh slint`).

## Shortcuts

| Press | To |
|---|---|
| <kbd>Ctrl</kbd> twice | Open the launcher |
| Type in a file list | Open the search bar in that window |
| <kbd>Ctrl</kbd>+<kbd>G</kbd> | In a file dialog: go to the Explorer folder |
| <kbd>Enter</kbd> | Open |
| <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | Show in folder |
| <kbd>Ctrl</kbd>+<kbd>1</kbd> to <kbd>9</kbd> | Open that result |
| <kbd>→</kbd> or <kbd>Ctrl</kbd>+<kbd>O</kbd> | Actions |
| <kbd>Tab</kbd> | Go into a folder, or complete the text |
| <kbd>Alt</kbd>+<kbd>P</kbd> | Preview (launcher) |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Settings (launcher) |
| <kbd>Esc</kbd> | Go back, then close |

## Build from source

You need Windows 10 22H2 or Windows 11 (x64), [Git](https://git-scm.com), [Rust](https://rustup.rs) 1.93 or newer with the MSVC toolchain, and the Visual Studio Build Tools with “Desktop development with C++”.

```sh
git clone https://github.com/rahee554/Fynder.git
cd Fynder
cargo run --release -p fynder
```

The program is written to `target\release\fynder.exe`. How the installer and the zip are made is in [docs/PACKAGING.md](docs/PACKAGING.md).

## Architecture

One process per user, a native UI thread and worker threads. Each drive has its own index: a snapshot file mapped into memory, plus the changes since. Results come from a scan of the names, so nothing reads the disk on each key press. More in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/DECISIONS.md](docs/DECISIONS.md).

| Crate | Role |
|---|---|
| `search-core` | Query parser, matching, ranking, usage history. No input or output |
| `index-engine` | The index of each drive: storage, snapshots, changes, search |
| `launcher-core` | Settings, commands, web keywords, calculator, saved history |
| `windows-platform` | Everything that calls Windows: file systems, keyboard, Explorer, shell |
| `app` (package `fynder`) | The program and its Slint interface |
| `bench` | Benchmarks |

## Privacy

- Everything stays on your computer. There is no account, no telemetry and no update check. A web keyword opens your browser, and only when you press Enter.
- The index holds names, folders, sizes and dates, never the contents of files. It is in `%LOCALAPPDATA%\Fynder`, with your settings and history. History holds what you open, the folders you visit in Explorer and what Windows lists as recently used. One switch turns it off.
- Fynder uses a low-level keyboard hook for double Ctrl and for typing in Explorer. Windows shows such a hook every key press. Fynder turns keys into text only when a file list has the focus, and never logs or stores them.
- Fynder does not load code into other programs.

The details are on the [privacy page](https://rahee554.github.io/Fynder/privacy.html) and in [docs/SECURITY.md](docs/SECURITY.md). Please report security problems [in private](SECURITY.md).

## Contributing

Reports from real machines help most right now: odd drives, unusual dialogs, keyboard layouts, screen readers. Read [CONTRIBUTING.md](CONTRIBUTING.md) before you open a pull request. The project follows a [Code of Conduct](CODE_OF_CONDUCT.md).

## Licence

Fynder is released under the [MIT licence](LICENSE).

The interface is made with [Slint](https://slint.dev), which has its own licences. The wordmark is set in Archivo (SIL Open Font License 1.1).

Fynder is an independent project. It is not affiliated with Listary or voidtools. Windows is a trademark of Microsoft.
