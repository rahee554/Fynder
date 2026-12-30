<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Automatic updates

Fynder looks for a new version one minute after it starts, then every four hours, and when the launcher opens and the last look was over an hour ago (15 minutes after a failed one; the times are in `launcher-core/src/update.rs`). It downloads the new version, checks it, installs it and starts again, waiting in the tray as before. One switch turns all of it off: Settings > About.

## Which copies can do what
| Copy | How it is recognised | What happens |
|---|---|---|
| For one user, the normal installation (`%LOCALAPPDATA%\Programs\Fynder`) | the entry of our `AppId` under `HKCU\...\Uninstall` names the folder of the running program | Everything by itself, while the computer is idle. Windows never asks |
| For all users (`C:\Program Files\Fynder`) | the same entry under `HKLM` | Downloaded and checked by itself. Then Fynder offers "Update now"; one click, and Windows asks for permission |
| Portable (folder `fynder-data` next to the program) | that folder | Everything by itself, while the computer is idle |
| Any other, such as a build of your own | none of the above | Never looks by itself. "Check now" names the new version and opens its page |

"Idle" is: no window of Fynder open, no file operation that was started from Fynder still running, no key or mouse for a minute, no full-screen program, no scan running. A Fynder that runs as administrator installs nothing by itself; it offers the update.

**"Update now"** shows in four places as long as a version is ready: a message in the corner of the screen (`update_ui.rs`); the first entry of the tray menu; and one short line at the bottom of the launcher, which a click or Ctrl+U takes. Nothing of it takes the keyboard.

The message says "Fynder x is ready" with "Update now", "What's new" (the page of the release) and "Later". It is shown once per version, and again a day later while Fynder runs. It waits while a full-screen program is in front. It does not come with `updates.automatic` off, or while the settings window is open, which shows the same. If the window can not be made, a message of the tray icon takes its place.

**Where Setup installs (owner, 2026-12-25).** Until 0.1.0 Setup installed to `C:\Program Files` with an administrator prompt. From the next version it installs for the user, without any prompt, so that updates need none either. Its first page still offers "for all users", which the turbo scan needs, because that asks for administrator rights only from a folder that other programs can not write to. An existing installation in `C:\Program Files` stays there. `C:\ProgramData` is no place for a program: every account may add files there.

## What is online
| Address | Made by |
|---|---|
| `https://rahee554.github.io/Fynder/latest.json` | `.github/workflows/pages.yml`, from the latest release. A release starts that workflow. Not in the repository |
| `https://github.com/rahee554/Fynder/releases/download/v<version>/Fynder-Setup.exe` or `Fynder-Portable.zip` | `.github/workflows/release.yml`. The same files are there with the version in their name, for people. These two names may never change or go: every Fynder since 0.2.0 asks for them |

    {"version":"0.2.0",
     "setup":{"size":7618401,"sha256":"<64 hex digits>"},
     "portable":{"size":7703765,"sha256":"<64 hex digits>"}}

The program puts the second address together itself, from the version. The file has no addresses, so that it can not send Fynder elsewhere. Unknown fields are ignored. Pre-releases are never offered. Nothing about the user or the computer is sent: a plain `GET` with the user agent `Fynder`.

## In the program
1. The running Fynder starts itself again as `fynder.exe --look-for-update <setup|portable|none> <folder>`, like the helper of the turbo scan: no window, no instance check. This process does all network work and ends, so the one in the tray never loads the network code (`winhttp.dll` is loaded late, and from System32 only) and its memory does not grow. It is ended after 15 minutes.
2. It reads `latest.json` (at most 16 KiB) and stops when the version is not higher than its own.
3. It downloads into `<folder>\<version>\`, at most the size that was named and never more than 64 MiB, and compares size and SHA-256. A file that is already there and right is used again. Nothing else may be in that folder.
4. It writes one line of JSON to its standard output and ends: `{"state":"current"}`, `{"state":"newer","version":"0.2.0"}` (kind `none`), `{"state":"ready","version":"0.2.0","file":"C:\\...","sha256":"..."}` or `{"state":"failed","why":"..."}`.
5. To install, Fynder opens the file so that nobody can change, replace or delete it, compares the SHA-256 once more through that handle, and keeps the handle until it ends. What it starts is the path of that handle, so a link on the way can not lead elsewhere.
   - Setup: starts `Fynder-Setup.exe /SILENT /SUPPRESSMSGBOXES /NORESTART /UPDATE=1`, for one user with `/VERYSILENT` and `/CURRENTUSER`, for all users with `/ALLUSERS`. Not with `runas`: Setup asks for the rights itself and so still knows who the user is. If Setup ends while Fynder still runs, nothing was installed: Fynder says so when the user had asked, and offers it again.
   - Portable: unpacks with `%SystemRoot%\System32\tar.exe` into `<folder>`, renames `fynder.exe` to `fynder-old.exe`, moves the new files in, ends, and starts the new program as its last act. If anything fails, also the start of the new program, the old one comes back. The next start deletes `fynder-old.exe`.
6. A version is installed by itself once. `<folder>\tried.txt` holds the last one; if the program is still older afterwards, only the user can start that update again. Without this a faulty release would go round in circles.

`<folder>` is `update` in the data folder. It is emptied when its version is not newer than the program.

## Setup
`PrivilegesRequired=lowest`, `PrivilegesRequiredOverridesAllowed=dialog`, `UsePreviousPrivileges=yes`: for one user by default, for all users on request (`/ALLUSERS` when silent), and an upgrade stays what it was.

Setup refuses a first installation of one kind while the other kind is installed, so that there are never two copies.

When Windows' question is refused, Setup ends before its own code runs, and Fynder is still running. In every other case, with `/UPDATE=1` Setup always starts Fynder again as the original user, whether it succeeded or not: with `--updated` when the new version is in place, else with `--background`. `--updated` is a start in the background that then says "Fynder 0.2.0 is installed" in the tray. Setup without that switch behaves as before.

## Settings
`updates.automatic` (default on). It is taken as off when the settings file could not be read, and after a damaged one was set aside, like the history. An imported file can turn it off, never on. "Check now" works with the switch off.

## Trust
- Transport is HTTPS with the certificate check of Windows; a redirect to plain HTTP is refused.
- The hash comes from the website and the file from the releases, both of the same GitHub repository. So whoever can publish there can reach every user of Fynder. This is the same trust as in a download by hand, but without a look by a person. Two-factor sign-in, protected tags and, later, a signature close more of that gap.
- The files are not signed, so the question of Windows says "Unknown publisher".

## Tests
A build with the feature `live-input` (never shipped) also accepts a second start with `--install-update`, handed to the running copy, as the click on "Update now". It takes `FYNDER_UPDATE_URL=http://127.0.0.1:<port>/` as the place of `latest.json` and of the files, and does not look by itself without it. With that variable it looks two seconds after the start and counts as idle at once. `scripts/test-update.ps1` runs installed, one-user and portable updates that way on GitHub's Windows.
