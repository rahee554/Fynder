<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Packaging and release

## Making a release
1. Set `version` under `[workspace.package]` in `Cargo.toml` and add a section `## [<version>] - <date>` to
   `CHANGELOG.md`; it becomes the text of the release.
2. After a change of `Cargo.lock` run `python scripts/licenses.py` (licence texts of the libraries).
   Check locally: `.\scripts\package.ps1` (options `-Version`, `-SkipBuild`, `-OutDir`; default `dist`).
   It writes `fynder-v<version>-windows-x64.zip` and, if Inno Setup 6.3 or later is installed,
   `fynder-<version>-windows-x64-setup.exe`, each with a `.sha256` file.
3. Test install, upgrade and uninstall in a virtual machine (checklist below).
4. Tag `v<version>` and push the tag. `.github/workflows/release.yml` builds the same files and publishes
   the release. Versions below 1.0 are marked as previews.

## Code signing
The files are not code signed yet. Windows SmartScreen may warn when they are downloaded or started
("More info", then "Run anyway"). Compare a download with its `.sha256` file: `Get-FileHash <file>`.

## What the installer changes
The first dialog asks who Fynder is for. **Only for me** is the default and needs no administrator
rights. **For all users** shows one administrator prompt and is needed for the turbo scan: Fynder asks
for administrator rights only when no other program can have replaced it (see
[DECISIONS.md](DECISIONS.md)). There is no service, driver or file association either way. Requires
x64-compatible Windows 10 1809 or later.

"Only for me" puts these in place. "For all users" uses `%ProgramFiles%\Fynder`, shortcuts for everyone
and `HKLM`, and leaves "start with Windows" to each user's Fynder settings.

| What | Where |
| --- | --- |
| Program (`fynder.exe`, `LICENSE`, `THIRD-PARTY-LICENSES.txt`, `README.md`, uninstaller) | `%LOCALAPPDATA%\Programs\Fynder` |
| Start menu shortcut | current user |
| Desktop shortcut (optional, off) | current user |
| Start with Windows (optional, off) | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Fynder` = `"<exe>" --background` |
| Entry under Installed apps | `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall` |

Settings, history and the index are written by the app to `%LOCALAPPDATA%\Fynder`, not by the installer.

A running Fynder is told to quit (`fynder.exe --quit`) before an upgrade or uninstall; Restart
Manager is the fallback. No process is forced to end. The optional boxes start unchecked on upgrades too; leaving them unchecked keeps the
existing shortcut and start-with-Windows setting.

## Silent switches
    fynder-<version>-windows-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
- `/SILENT` shows progress only; `/VERYSILENT` shows nothing.
- `/ALLUSERS` installs for all users (run it as administrator), `/CURRENTUSER` only for this one.
- `/TASKS="desktopicon,autostart"` selects the optional tasks (none by default).
- `/LOG="<file>"` writes a log.

A silent install does not start Fynder, and a silent upgrade does not restart it.

## Uninstalling
Settings > Apps > Installed apps > Fynder > Uninstall, or silently:

    "%LOCALAPPDATA%\Programs\Fynder\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART

This removes the program, shortcuts and the start-with-Windows entry. An interactive uninstall for
this user asks whether to delete `%LOCALAPPDATA%\Fynder` too; the default is to keep it. A silent uninstall always
keeps it. If Fynder can not be closed, a silent uninstall stops without removing anything.

For the portable zip: create an empty folder `fynder-data` next to `fynder.exe` to keep settings, history
and index there instead of in `%LOCALAPPDATA%\Fynder`. To remove it, turn off "start with Windows" in Fynder, quit it, delete the folder, and delete
`%LOCALAPPDATA%\Fynder` if the data is not wanted.

## Virtual machine checklist (not yet run)
- Install as a standard user: no elevation prompt; files, shortcut and Installed apps entry present.
- Install for all users: one prompt; the turbo scan button is enabled; a second user can start Fynder.
- Each optional task; the app's own start-with-Windows setting shows the matching state.
- Upgrade while Fynder runs: it closes and is replaced; a setting turned off stays off.
- Uninstall while Fynder runs: it closes; program, shortcuts and Run value are gone.
- Data question: No keeps the folder, Yes deletes it, silent uninstall keeps it.
