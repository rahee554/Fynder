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
   It writes `Fynder-Setup.exe` (if Inno Setup 6.7 or later is installed), `Fynder-Portable.zip` and
   `SHA256SUMS.txt`. The names have no version, so that
   `https://github.com/rahee554/Fynder/releases/latest/download/Fynder-Setup.exe` always works.
3. Push to `main`. When the packaging changed, `.github/workflows/release.yml` builds the files and runs
   `scripts/test-installer.ps1` on a clean Windows: install, start, upgrade, uninstall.
4. Tag and push the tag: `git tag v<version>` and `git push origin v<version>`. The same workflow runs all
   checks and the installer test and, if they pass, publishes the release with the three files. A tag with
   a suffix, such as `v0.2.0-rc1`, becomes a pre-release; every other one becomes the latest release.

## Code signing
The files are not code signed yet. Windows SmartScreen may warn when they are downloaded or started
("More info", then "Run anyway"), and the administrator prompt says "Unknown publisher". `SHA256SUMS.txt`
shows whether a download is damaged: `Get-FileHash <file>`. It lies next to the files, so it is no proof of
where they come from.

## What the installer changes
Setup installs for the whole computer, after one administrator prompt. It starts Fynder through Explorer, so
Fynder runs with the rights of the user. No other program of the user can replace it in `C:\Program Files`, which the turbo scan
needs (see [DECISIONS.md](DECISIONS.md)). There is no service, driver or file association. Requires
x64-compatible Windows 10 1809 or later.

| What | Where |
| --- | --- |
| Program (`fynder.exe`, `LICENSE`, `THIRD-PARTY-LICENSES.txt`, uninstaller `unins000.exe`) | `C:\Program Files\Fynder` |
| Start menu shortcut | all users |
| Desktop shortcut (optional, on) | all users |
| Start with Windows, waiting in the notification area (optional, on) | user who ran Setup (the administrator, if Setup was started as administrator): `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Fynder` = `"<exe>" --background` |
| Entry under Installed apps | `HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall` |

Settings, history and the index are written by the app to `%LOCALAPPDATA%\Fynder`, not by the installer.

A running Fynder is told to quit (`fynder.exe --quit`) before an upgrade or uninstall; Restart
Manager is the fallback. No process is forced to end. For an upgrade the optional boxes start unchecked,
which keeps the existing shortcut and start-with-Windows setting.

`/CURRENTUSER` installs without administrator rights into `%LOCALAPPDATA%\Programs\Fynder`, with everything
under the current user. The turbo scan is not available then. Such a copy has to be updated with
`/CURRENTUSER` again. Without that switch, `/DIR` is accepted only below `C:\Program Files`.

## Silent switches
    Fynder-Setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
- `/SILENT` shows progress only; `/VERYSILENT` shows nothing.
- `/TASKS="autostart,desktopicon"` selects the optional tasks, `/TASKS=""` none. Default: both for a first
  installation, none for an upgrade.
- `/LOG="<file>"` writes a log.

A silent install does not start Fynder, and a silent upgrade does not restart it.

## Uninstalling
Settings > Apps > Installed apps > Fynder > Uninstall, or silently:

    "C:\Program Files\Fynder\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART

This removes the program, the shortcuts and the start-with-Windows entry of every signed-in user. Settings,
history and index of each user stay in `%LOCALAPPDATA%\Fynder`, and the uninstaller says so: it runs as
administrator and must not delete in a place that other programs can change. After `/CURRENTUSER` it offers to
delete the folder. If Fynder can not be closed, a silent uninstall stops without removing anything.

The portable zip keeps settings, history and index in its folder `fynder-data`, next to `fynder.exe`. Without
that folder they go to `%LOCALAPPDATA%\Fynder`. Unpack it in a folder of your own and do not share it between
accounts: whoever can open the folder, or has the USB stick, can read the names of your files. To remove it, turn off "start with Windows" in Fynder, quit it and
delete the folder.

## What is tested
`scripts/test-installer.ps1` installs, starts, upgrades and uninstalls on GitHub's clean Windows and checks the
files, version, shortcuts, the entry under Installed apps, start with Windows, that a start with
`--background` shows no window, and that nothing but the data folder is left. By hand, in a virtual machine:
- The wizard itself, at 100 and 150 percent, and the administrator prompt.
- A standard user with the password of an administrator: start with Windows belongs to the standard user.
- The turbo scan button is enabled; a second user can start Fynder.
- `/CURRENTUSER`: no prompt; the question about the data (No keeps the folder, Yes deletes it).
