<p align="center">
  <a href="https://rahee554.github.io/Fynder/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg">
      <img src="assets/brand/logo.svg" alt="Fynder" width="306" height="80">
    </picture>
  </a>
</p>

<h3 align="center">Type a few letters. Open the file.</h3>

<p align="center">A fast, light file search and launcher for Windows. It works right inside File Explorer.</p>

<p align="center">
  <a href="https://github.com/rahee554/Fynder/releases"><img src="https://img.shields.io/github/v/release/rahee554/Fynder?label=release&color=2463ff" alt="Latest release"></a>
  <a href="https://github.com/rahee554/Fynder/actions/workflows/ci.yml"><img src="https://github.com/rahee554/Fynder/actions/workflows/ci.yml/badge.svg" alt="CI status"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-2463ff" alt="Windows 10 and 11">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/made%20with-Rust-2463ff?logo=rust&logoColor=white" alt="Made with Rust"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-2463ff" alt="Licence: MIT"></a>
  <br>
  <a href="https://github.com/rahee554"><img src="https://img.shields.io/badge/author-Raheel%20Ahmad-12182b" alt="Author: Raheel Ahmad"></a>
  <a href="https://artflow.pk"><img src="https://img.shields.io/badge/powered%20by-Artflow%20Studio-12182b" alt="Powered by Artflow Studio"></a>
</p>

<p align="center">
  <a href="https://github.com/rahee554/Fynder/releases/latest/download/Fynder-Setup.exe"><b>Download for Windows</b></a> ·
  <a href="https://rahee554.github.io/Fynder/">Website</a> ·
  <a href="https://rahee554.github.io/Fynder/docs.html">User guide</a> ·
  <a href="docs/README.md">Developer docs</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/explorer-dark.png">
    <img src="assets/screenshots/explorer-light.png" alt="A file manager window. In its bottom-right corner the Fynder bar lists matches for the typed letters, in sections from near to far." width="860">
  </picture>
</p>

## Why Fynder

| | |
|---|---|
| **Type in Explorer** | Click into a folder and type. Results open in the corner of that window: this folder first, then this drive, then the others. |
| **Launcher anywhere** | Tap <kbd>Ctrl</kbd> twice. Files, folders, apps, commands, web searches and sums share one list. |
| **Quick Switch** | <kbd>Ctrl</kbd>+<kbd>G</kbd> moves an open or save dialog to the folder you have open in Explorer. |
| **Deep search** | A full window with columns, filters, a preview and saved searches. Rename many files at once, keep named baskets, find duplicates, empty files and empty folders, see what takes the space, export the list, and undo with Ctrl+Z. |
| **Work on many at once** | Tick files from any drive in any list, with the mouse or as in Explorer with <kbd>Shift</kbd> and <kbd>Ctrl</kbd>. Copy, move or tag them, or drag them into another program. |
| **Remembers for you** | Files you opened and folders you visited rise to the top. One switch turns that off. |
| **Updates itself** | Looks every few hours, says when a new version is ready, installs by itself, and one switch turns that off. |
| **Private** | No account, no telemetry, no ads. Your names and searches stay on your computer. |

## Light on your computer

Fynder is one small program without a background service. Measured with the release build on Windows 11, with **7.4 million files and folders** on eight drives:

| Fynder is | Memory in use |
|---|---|
| Waiting in the notification area | **8 to 21 MB** |
| Showing the launcher | 17 MB |
| Showing the launcher, after four searches | 20 MB |
| Showing deep search with results | 27 MB |

- **What the number means:** memory that belongs to Fynder alone, as in the Memory column of Task Manager. The index is a set of files on the disk (618 MB here). While you search, Windows keeps parts of them in its file cache, and takes that back when another program needs it. A ninth drive was still being indexed for the first time, and that is part of these numbers.
- **Peaks:** Fynder reserved up to 23 MB after the start and up to 105 MB for a moment during searches in the deep search window.
- **Speed:** four deep searches over all of it took 6 to 27 ms. On a GitHub server with four threads and made-up file names, a common word takes 0.7 ms in 1 million files and 3 to 4 ms in 5 million.
- **Indexed once:** later starts load the saved index and only pick up what changed. The very first index takes longer and needs more memory for that time, up to 505 MB here: about two minutes for 4.3 million items on an SSD, and over an hour for 2.9 million on a busy hard disk.

## A closer look

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/launcher-dark.png">
        <img src="assets/screenshots/launcher-light.png" alt="The launcher with results for report, matching letters in colour">
      </picture>
      <br><sub><b>The launcher</b></sub>
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/launcher-actions-dark.png">
        <img src="assets/screenshots/launcher-actions-light.png" alt="The list of actions beside the results">
      </picture>
      <br><sub><b>Actions</b> for a result, with →</sub>
    </td>
  </tr>
  <tr>
    <td>
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/launcher-preview-dark.png">
        <img src="assets/screenshots/launcher-preview-light.png" alt="A picture preview beside the results">
      </picture>
      <br><sub><b>Preview</b> with Alt+P</sub>
    </td>
    <td>
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/deep-search-dark.png">
        <img src="assets/screenshots/deep-search-light.png" alt="The deep search window with filters, a table and a preview pane">
      </picture>
      <br><sub><b>Deep search</b> with Ctrl+F</sub>
    </td>
  </tr>
</table>

<p align="center"><sub>The real interface with made-up files. The Explorer window behind the search bar is a drawing. <a href="https://rahee554.github.io/Fynder/features.html">All features and pictures</a></sub></p>

## Install

1. Download **[Fynder-Setup.exe](https://github.com/rahee554/Fynder/releases/latest/download/Fynder-Setup.exe)** and run it. It installs for you, into `%LOCALAPPDATA%\Programs\Fynder`, without an administrator prompt.
2. Fynder indexes your drives once. The drive that holds Windows (C:) is left out until you switch it on in Settings, Indexing; your personal folders (Downloads, Desktop, Documents, Pictures, Music, Videos) are always found, and so is any folder you stay in. From then on it starts with Windows and waits in the notification area.
3. Tap <kbd>Ctrl</kbd> twice, or type in any Explorer window.

The first dialog of Setup also offers **for all users**, which installs to `C:\Program Files\Fynder` with one administrator prompt. Choose it for several accounts, or for the faster turbo scan. Windows then asks once for each update. A copy that is already in Program Files stays there.

Prefer not to install? Unpack [Fynder-Portable.zip](https://github.com/rahee554/Fynder/releases/latest/download/Fynder-Portable.zip) and start `fynder.exe`. All versions are under [Releases](https://github.com/rahee554/Fynder/releases). To remove Fynder: Settings > Apps > Installed apps.

> [!NOTE]
> Version 0.5 is a public preview. The files are not code signed yet, so Windows SmartScreen may ask before the first start: choose **More info**, then **Run anyway**. `SHA256SUMS.txt` in each release has the checksums.

## Shortcuts

| Press | To |
|---|---|
| <kbd>Ctrl</kbd> twice | Open the launcher; twice again for deep search |
| Letters, in a file list | Search from that folder outwards |
| <kbd>Enter</kbd> | Open |
| <kbd>Shift</kbd>+<kbd>Enter</kbd> | Show the file in its folder |
| <kbd>Ctrl</kbd>+<kbd>1</kbd> to <kbd>9</kbd> | Open that result |
| <kbd>→</kbd> or <kbd>Ctrl</kbd>+<kbd>O</kbd> | Actions: copy path, rename, terminal, recycle and more |
| <kbd>Tab</kbd> | Go into a folder, or complete the text |
| <kbd>↑</kbd> on the first row | Actions for the folder you are in |
| <kbd>Ctrl</kbd> held, <kbd>Shift</kbd> twice, in Explorer | Menu of the open folder |
| <kbd>Alt</kbd>+<kbd>P</kbd> / <kbd>Ctrl</kbd>+<kbd>F</kbd> / <kbd>Ctrl</kbd>+<kbd>,</kbd> | Preview / deep search / settings |
| <kbd>Ctrl</kbd>+<kbd>G</kbd>, in a file dialog | Go to the folder that is open in Explorer |

## Search syntax

| Type | To get |
|---|---|
| `budget 2025` | Names with both words, in any order |
| `qrep` | “Quarterly report”: first letters are enough |
| `"exact phrase"`, `-draft` | This text exactly; without this word |
| `E: report`, `"D:\My Work" invoice` | Only this drive; only below this folder |
| `ext:rs;toml`, `*.pdf`, `doc:` `pic:` `video:` `folder:` | A kind of file |
| `size:>100mb`, `modified:7d` | Size and date |
| `recent:` `fav:` | What you opened lately, your favorites |
| `(1240 + 380) * 1.2`, `5 ft in cm` | A sum, a unit |
| `lock`, `terminal`, `g slint`, `gh slint` | Commands and web searches |

Everything combines: `E: doc: report modified:month -draft`. See the [full reference](https://rahee554.github.io/Fynder/docs.html#syntax).

## Build from source

You need Windows 10 1809 or later (x64), [Rust](https://rustup.rs) 1.93 or newer with the MSVC toolchain, and the Visual Studio Build Tools with “Desktop development with C++”.

```sh
git clone https://github.com/rahee554/Fynder.git
cd Fynder
cargo run --release -p fynder
```

<details>
<summary>How it is built</summary>

One process per user, a native interface thread and worker threads. Each drive has its own index: a snapshot file mapped into memory, plus the changes since, which come from the NTFS change journal without administrator rights and without a service. Results come from a scan of the names, so nothing reads the disk on each key press.

| Crate | Role |
|---|---|
| `search-core` | Query parser, matching, ranking, usage history. No input or output |
| `index-engine` | The index of each drive: storage, snapshots, changes, search |
| `launcher-core` | Settings, commands, web keywords, calculator, saved history |
| `windows-platform` | Everything that calls Windows: file systems, keyboard, Explorer, shell |
| `app` (package `fynder`) | The program and its [Slint](https://slint.dev) interface |
| `bench` | Benchmarks |

More in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/DECISIONS.md](docs/DECISIONS.md) and [docs/PACKAGING.md](docs/PACKAGING.md).
</details>

## Privacy

- The index holds names, folders, sizes and dates, never the contents of files. It stays in `%LOCALAPPDATA%\Fynder` with your settings and history. The portable version keeps them next to the program.
- Every few hours Fynder asks the project's website, a page on GitHub, whether there is a new version, and downloads it from GitHub. It sends nothing about you or your computer; GitHub sees your IP address, as with any page. Settings > About turns this off.
- Otherwise Fynder does not go online by itself. A web keyword opens your browser, and only when you press Enter.
- A low-level keyboard hook makes double Ctrl and typing in Explorer possible. Windows shows such a hook every key press. Fynder turns keys into text only when a file list has the focus, and never logs or stores them.

Details: [privacy page](https://rahee554.github.io/Fynder/privacy.html) and [docs/SECURITY.md](docs/SECURITY.md). Please report security problems [in private](SECURITY.md).

## Contributing

Reports from real machines help most: odd drives, unusual dialogs, keyboard layouts, screen readers. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md). The state of each feature is in [docs/PARITY.md](docs/PARITY.md).

## Author and licence

Made by [Raheel Ahmad](https://github.com/rahee554), powered by [Artflow Studio](https://artflow.pk). Released under the [MIT licence](LICENSE).

The interface is made with [Slint](https://slint.dev), which has its own licences. The wordmark is set in Outfit (SIL Open Font License 1.1). Fynder is an independent project and is not affiliated with Listary or voidtools. Windows is a trademark of Microsoft.
