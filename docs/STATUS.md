<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Status

Release 0.1.0 candidate at {{COMMIT}}. Branch `sf-13-parity`. Not yet a released build: the gates in docs/TASKS.md are not all passed.

## Where things stand
- Live run on a hidden Windows 11 desktop (build 26300), release build of 9b8c972, 105-item sample index: launcher typing and arrow keys; Ctrl+, opens settings with all nine pages; closing hides it; tray menu opens and closes with Esc; tray > Settings works; a second start shows the launcher; Alt+F4 hides the launcher and it comes back; Ctrl+F opens deep search and typing gives results.
- Not run live: Explorer type-to-search, Quick Switch in real dialogs, double Ctrl, drag and drop, the widget, the installer.
- Review status: no critical, high or medium finding is open in the latest round for each review track (docs/reviews). The low findings of the last rounds are fixed too; what is accepted is listed in docs/SECURITY.md.

## Memory and CPU
- Idle and running memory and CPU with all drives: {{REAL}}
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
| {{COMMIT}} | Workspace tests | {{TESTS}} | whole workspace |
| {{COMMIT}} | Clippy with warnings as errors | {{CLIPPY}} | whole workspace |
| {{COMMIT}} | Installer build by `scripts/package.ps1` | {{PACKAGE}} | installer and zip |

## Not done for 0.1.0
- VM checklist in docs/PACKAGING.md (install, upgrade, uninstall as a standard user).
- Code signing (installer and zip are unsigned; SmartScreen warns).
- A look by the reviewers at the fixes for the last low findings (SF-16a S1 to S3, SF-16b R2 to R6, SF-19 N1 to N7).
- Screen reader, IME and touch tests.
- Benchmarks at 100k, 1M and 5M records.
