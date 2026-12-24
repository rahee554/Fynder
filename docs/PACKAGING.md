<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="28"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Packaging and release

## Making a release
1. Set `version` under `[workspace.package]` in `Cargo.toml`.
2. Check locally: `.\scripts\package.ps1` (options `-Version`, `-SkipBuild`, `-OutDir`; default `dist`).
   It writes `fynder-v<version>-windows-x64.zip`, its `.sha256` and, if Inno Setup 6.3 or later is
   installed, `fynder-<version>-windows-x64-setup.exe`.
3. Test install, upgrade and uninstall in a virtual machine (checklist below).
4. Tag `v<version>` and push the tag. `.github/workflows/release.yml` builds the same files and creates
   a draft release. Edit the notes and publish it.

## Code signing
The files are not code signed yet. Windows SmartScreen may warn when they are downloaded or started
("More info", then "Run anyway"). Compare the zip with its checksum: `Get-FileHash <file>.zip`.

## What the installer changes
Everything is per user. It needs no administrator rights and installs no service, driver or file
association. Requires x64-compatible Windows 10 1809 or later.

| What | Where |
| --- | --- |
| Program (`fynder.exe`, `LICENSE`, `README.md`, uninstaller) | `%LOCALAPPDATA%\Programs\Fynder` |
| Start menu shortcut | current user |
| Desktop shortcut (optional, off) | current user |
| Start with Windows (optional, off) | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Fynder` = `"<exe>" --background` |
| Entry under Installed apps | `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall` |

Settings, history and the index are written by the app to `%LOCALAPPDATA%\Fynder`, not by the installer.

A running Fynder is asked to close (Restart Manager) before an upgrade or uninstall. No process is
forced to end. The optional boxes start unchecked on upgrades too; leaving them unchecked keeps the
existing shortcut and start-with-Windows setting.

## Silent switches
    fynder-<version>-windows-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
- `/SILENT` shows progress only; `/VERYSILENT` shows nothing.
- `/TASKS="desktopicon,autostart"` selects the optional tasks (none by default).
- `/NOCLOSEAPPLICATIONS` does not ask a running Fynder to close.
- `/LOG="<file>"` writes a log.

A silent install does not start Fynder, and a silent upgrade does not restart it.

## Uninstalling
Settings > Apps > Installed apps > Fynder > Uninstall, or silently:

    "%LOCALAPPDATA%\Programs\Fynder\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART

This removes the program, shortcuts and the start-with-Windows entry. An interactive uninstall asks
whether to delete `%LOCALAPPDATA%\Fynder` too; the default is to keep it. A silent uninstall always
keeps it. If Fynder can not be closed, a silent uninstall stops without removing anything.

For the portable zip: turn off "start with Windows" in Fynder, quit it, delete the folder, and delete
`%LOCALAPPDATA%\Fynder` if the data is not wanted.

## Virtual machine checklist (not yet run)
- Install as a standard user: no elevation prompt; files, shortcut and Installed apps entry present.
- Each optional task; the app's own start-with-Windows setting shows the matching state.
- Upgrade while Fynder runs: it closes and is replaced; a setting turned off stays off.
- Uninstall while Fynder runs: it closes; program, shortcuts and Run value are gone.
- Data question: No keeps the folder, Yes deletes it, silent uninstall keeps it.
