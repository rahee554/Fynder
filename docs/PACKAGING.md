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
   It writes `fynder-setup-v<version>.exe` (if Inno Setup 6.7 or later is installed), `fynder-portable-v<version>.zip`,
   the same two files as `Fynder-Setup.exe` and `Fynder-Portable.zip`, and `SHA256SUMS.txt`. People download the first
   two. The names without a version must stay in every release: each installed Fynder updates itself with them, and
   `https://github.com/rahee554/Fynder/releases/latest/download/Fynder-Setup.exe` always works. The website links to
   them in the repository; `pages.yml` puts the names with the version there when it publishes the pages.
3. Push to `main`. When the packaging changed, `.github/workflows/release.yml` builds the files and runs
   `scripts/test-installer.ps1` on a clean Windows: install, start, upgrade, uninstall.
4. Wait until the CI workflow of that commit is green. A `v*` tag can not be moved or deleted again (GitHub rule
   "Protect releases"), so a tag on a commit that fails costs its version number, as 0.5.0 did.
5. Tag and push the tag: `git tag v<version>` and `git push origin v<version>`. The same workflow runs all
   checks and the installer test and, if they pass, publishes the release with the five files. Every installed
   Fynder offers a normal release to itself within a day, so run the Live workflow (group `update`) first. A tag with
   a suffix, such as `v0.2.0-rc1`, becomes a pre-release; every other one becomes the latest release.

## Code signing
The files are not code signed yet. Windows SmartScreen may warn when they are downloaded or started
("More info", then "Run anyway"), and the administrator prompt says "Unknown publisher". `SHA256SUMS.txt`
shows whether a download is damaged: `Get-FileHash <file>`. It lies next to the files, so it is no proof of
where they come from.

## What the installer changes
By default Setup installs for the user who starts it, without any prompt, so that [updates](UPDATE.md) need none
either. Its first dialog offers "for all users": one administrator prompt, `C:\Program Files\Fynder`. The turbo
scan needs that, because no other program of the user can replace the program there (see
[DECISIONS.md](DECISIONS.md)). Either way Fynder runs with the rights of the user, and there is no service,
driver or file association. Requires x64-compatible Windows 10 1809 or later.

| What | For me (default, `/CURRENTUSER`) | For all users (`/ALLUSERS`) |
| --- | --- | --- |
| Program (`fynder.exe`, `LICENSE`, `THIRD-PARTY-LICENSES.txt`, uninstaller) | `%LOCALAPPDATA%\Programs\Fynder` | `C:\Program Files\Fynder` |
| Start menu and desktop shortcut (desktop optional, on) | this user | all users |
| Start with Windows, waiting in the notification area (optional, on) | this user | the user who ran Setup: `HKCU\...\Run`, value `Fynder` = `"<exe>" --background` |
| Entry under Installed apps | `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall` | the same under `HKLM` |

Settings, history and the index are written by the app to `%LOCALAPPDATA%\Fynder`, not by the installer.

- **An upgrade stays what it was.** Setup finds the existing copy and uses its kind without asking, also when it
  is silent. A 0.1.0 copy in Program Files stays there.
- **Never two copies.** A first installation of one kind is refused while the other kind is there. To change the
  kind, uninstall first; settings and index can be kept.
- **"Run as administrator" with somebody else's password**, keeping "for me": Setup says whose profile it would
  install into, and Cancel is the default (silent: nothing is installed).
- `/DIR` is accepted for all users only below `C:\Program Files`.

A running Fynder is told to quit (`fynder.exe --quit`) before an upgrade or uninstall; Restart
Manager is the fallback. No process is forced to end. For an upgrade the optional boxes start unchecked,
which keeps the existing shortcut and start-with-Windows setting.

## Silent switches
    Fynder-Setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
- `/SILENT` shows progress only; `/VERYSILENT` shows nothing.
- `/TASKS="autostart,desktopicon"` selects the optional tasks, `/TASKS=""` none. Default: both for a first
  installation, none for an upgrade.
- `/LOG="<file>"` writes a log.

- `/CURRENTUSER` and `/ALLUSERS` name the kind of installation. Without them a first silent installation with
  `/SUPPRESSMSGBOXES` is for the user; without `/SUPPRESSMSGBOXES` Setup asks.
- `/UPDATE=1` is how Fynder updates itself: Setup starts it again as the user in every case, with `--updated`
  after success and with `--background` otherwise ([UPDATE.md](UPDATE.md)).

Otherwise a silent install does not start Fynder, and a silent upgrade does not restart it.

## Uninstalling
Settings > Apps > Installed apps > Fynder > Uninstall, or silently:

    "%LOCALAPPDATA%\Programs\Fynder\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART

For all users the folder is `C:\Program Files\Fynder`.

This removes the program, the shortcuts and the start-with-Windows entry. Settings, history and index stay in
`%LOCALAPPDATA%\Fynder`. For an installation for one user the uninstaller offers to delete that folder. For all
users it removes the start-with-Windows entry of every signed-in user and only says where the data of each user
is: it runs as administrator and must not delete in a place that other programs can change. If Fynder can not be closed, a silent uninstall stops without removing anything.

The portable zip keeps settings, history and index in its folder `fynder-data`, next to `fynder.exe`. Without
that folder they go to `%LOCALAPPDATA%\Fynder`. Unpack it in a folder of your own and do not share it between
accounts: whoever can open the folder, or has the USB stick, can read the names of your files. To remove it, turn off "start with Windows" in Fynder, quit it and
delete the folder.

## What is tested
`scripts/test-installer.ps1` runs on GitHub's clean Windows: for one user and for all users, install, start,
refusal of a second copy, upgrade while it runs, uninstall, with the files, version, shortcuts, the entry under
Installed apps and start with Windows; and an upgrade of the released 0.1.0 that must stay in Program Files.
`scripts/test-update.ps1` (workflow Live, group `update`) lets all three kinds of copy update themselves. GitHub's
account is an administrator that Windows never asks, so the administrator prompt is not covered. By hand, in a
virtual machine:
- The wizard and its first dialog, at 100 and 150 percent, and the administrator prompt, also refused during an
  update.
- A standard user with the password of an administrator: for all users, start with Windows belongs to the
  standard user; "Run as administrator" with the default choice shows the warning about the other account.
- The turbo scan button is enabled for all users; a second user can start Fynder.
- The uninstaller's question about the data (No keeps the folder, Yes deletes it).

## The website and `latest.json`
`.github/workflows/pages.yml` publishes `site/` and writes `latest.json` from the latest release
(`scripts/latest-json.py`); it stops when a file is missing or a digest differs from `SHA256SUMS.txt`. After a
release that is not a pre-release, `release.yml` starts it and waits until the website names the new version.
If that step fails, the release is there but Fynder does not offer it yet: `gh workflow run pages.yml --ref main`.
