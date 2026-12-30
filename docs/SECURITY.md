<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Security and privacy

Three rounds of security review are in `docs/reviews/` (SF-16, SF-16a, SF-16b). **No critical, high or medium finding is open.** The last two medium findings (N1c, N4b) were closed in a check after round 3. The low findings of that check and of SF-16b round 3 are fixed, but no reviewer has looked at those fixes yet.

## Rules in force
- Least privilege. Per-user data. No telemetry, no account, no network listener, no credential storage.
- One request leaves by itself, to look for a new version ([UPDATE.md](UPDATE.md)): after a start, then every four hours and when the launcher opens after more than an hour, a plain `GET` to the project's website with no data about the user; GitHub sees the IP address. It runs in a short-lived process of its own. `updates.automatic` turns it off.
- No general key logging and no clipboard collection. The keyboard hook reads keys only to start type-to-search in a file list, the desktop or a file dialog; other keys are not stored (DECISIONS).
- Names in folders the user may not list never reach the index. The normal scan uses the user's rights. The turbo scan drops such names before they are stored (`ntfs/gate.rs`, `index-engine/src/builder.rs`).
- No silent elevation. The turbo scan asks once through UAC; the elevated copy exits after its scan.
- Named pipes of the turbo scan carry an ACL for the current user and Built-in Administrators only (`ntfs/elevated.rs`, SDDL `D:P(A;;GA;;;<user>)(A;;GA;;;BA)`).
- Paths and arguments are passed as typed arguments, not through a shell string. Batch files are quoted (commit 81da7a7).
- Recycle Bin for delete, with a confirmation that says "Cancel" first (`app/src/deep/remove.rs`). Permanent deletion only in deep search, with Shift held (`shell/remove.rs`): it asks first, except for files of 0 bytes and empty folders, which are looked at again while nobody else can write into them. A link goes without what it leads to; drives and paths that Windows would change are refused; no elevation.
- Icons and previews are not fetched from another computer (commit 81da7a7 and `shell/icons.rs`).
- Custom commands and custom actions need user configuration. Dangerous actions (recycle, run as administrator, shut down, restart, sign out) ask first (DECISIONS).

## How access is kept
- The index only holds names that this user may list, so results are not checked again when they are shown. Opening a result uses the user's own rights.
- When the rights of a folder change, the change journal reports it and the names below are removed or listed again.
- Fynder does not index at all while it runs as administrator, so names that only an administrator may list never land in the user's index.
- Each volume of a turbo scan has its own pipe with a random name (`ntfs/elevated.rs`).

## Review status
| Finding of round 1 | State |
|---|---|
| H1 a result makes Windows log on to a remote server (icon path) | Closed. Later forms: `%NAME%`, trailing dots and linked folders closed in round 2; paths over 259 characters (N1c) closed after round 3 |
| M1 to M3, L4, L5 protected names | Closed: such names no longer reach the index |
| M4 turbo scan raises a program that others can replace | Closed: only offered when program and folders are protected; DLLs load from System32 only |
| M5, L10 history when settings cannot be read | Closed |
| L1, L2, L9 command lines | Closed. Later: PowerShell and `cmd /c` rules closed; programs next to the selected file (N4b) closed after round 3 |
| L3 command line in the administrator question | Closed |
| L6, L7 network access at start and in previews | Closed |
| L8 image codecs run inside Fynder | Accepted: PNG, JPEG, GIF, BMP, WebP and ICO only, checked by content, size limited |
| L11 odd names | Closed |

### Accepted
- **Start menu icons:** the shell reads the icon of a Start menu entry wherever its shortcut points, also on a network share. Who can write to the Start menu can run programs at sign-in anyway.
- **Rights of a drive's root folder:** see DECISIONS.
- **`cmd` lines** were checked by reading and by tests of the produced text, not by running hostile names through a real `cmd`.

## Updates
Who can publish on the GitHub repository can reach every copy of Fynder that updates itself: the hash comes from the website and the file from the releases of the same repository ([UPDATE.md](UPDATE.md), Trust). The files are not signed. The default installation is in the user's own folder, where other programs of that user can replace `fynder.exe`; the installation for all users in `C:\Program Files` is protected from that, and only there the turbo scan is offered. The update code was reviewed apart ([SF-30](reviews/SF-30-updater.md)): no critical, high or medium finding is open.

## Still needed before release
- Code signing: the installer and zip are not signed (docs/PACKAGING.md).
- Fuzzing of the journal, the parser and the pipe stream (docs/PRODUCT.md): not done.
- Malicious file names, UNC paths, links and rights changes on a Windows VM, and the turbo scan with a real administrator prompt: not run.

## Dependencies
Check licences and advisories before any new dependency. No dependency audit is recorded in this repository.
