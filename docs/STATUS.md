<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Status

Release 0.1.0 candidate at 1c0d032. Not yet a released build: the gates in docs/TASKS.md are not all passed.

## Where things stand
- Live run on a hidden Windows 11 desktop (build 26300), release build of 9b8c972, 105-item sample index: launcher typing and arrow keys; Ctrl+, opens settings with all nine pages; closing hides it; tray menu opens and closes with Esc; tray > Settings works; a second start shows the launcher; Alt+F4 hides the launcher and it comes back; Ctrl+F opens deep search and typing gives results.
- Not run live: Explorer type-to-search, Quick Switch in real dialogs, double Ctrl, drag and drop, the widget, the installer.
- Review status: no critical, high or medium finding is open in the latest round for each review track (docs/reviews). The low findings of the last rounds are fixed too; what is accepted is listed in docs/SECURITY.md.

## Memory and CPU
- With real drives, release build of a32620d with 8 real volumes, 5.5 million items, on a busy machine: start with a saved index ready after about 6 s, peak private memory 72 MB; in the tray 27 to 33 MB private working set; after a deep search 49 MB; index files 476 MB. First full index: peak 824 MB private, being reduced. Processor use while idle: 1.6 to 2.4 % of one core, with other programs writing thousands of files.
- Program alone (105-item sample index, a32620d): 10 MB private memory; 0.8 to 4 MB private working set while hidden.
- Earlier preview (a5ae8e7, Windows 11, 105-item sample index): idle private working set 1.4 to 1.7 MB; 9.2 MB in use. Not representative of real drives.
- Real C: drive, walker only, no admin, first scan: 4.57 million entries in 50.6 s and 23.5 s (two runs, a5ae8e7).
- Turbo scan with real elevation: not run.

## Evidence log
| Commit | Command or action | Result | Scope |
|---|---|---|---|
| a5ae8e7 | `cargo test --workspace` | 254 passed, 0 failed, 18 ignored | whole workspace |
| 81da7a7 | `cargo test -p windows-platform` | 119 passed | windows-platform |
| 4b2c8e5 | index-engine, launcher-core, windows-platform tests | 17; 89; 124 passed (17 ignored) | three crates |
| 92f8274 | `cargo test -p windows-platform` | 144 passed, 0 failed, 17 ignored | windows-platform |
| 9b8c972 | Release build, live run (above) | see Where things stand | launcher, settings, tray, deep search |
| a32620d | `cargo test --workspace` | 323 passed, 0 failed, 18 ignored | whole workspace |
| 1c0d032 | Clippy with warnings as errors | clean | fynder and windows-platform; one finding of the workspace run at a32620d is fixed in 4ee06d2 |
| a32620d | Installer build by `scripts/package.ps1` | setup 7.11 MB, zip 6.97 MB | not installed or published; the build after 4ee06d2 no longer needs the Visual C++ runtime |

## Not done for 0.1.0
- VM checklist in docs/PACKAGING.md (install, upgrade, uninstall as a standard user).
- Code signing (installer and zip are unsigned; SmartScreen warns).
- A look by the reviewers at the fixes for the last low findings (SF-16a S1 to S3, SF-16b R2 to R6, SF-19 N1 to N7).
- Screen reader, IME and touch tests.
- Benchmarks at 100k, 1M and 5M records.
