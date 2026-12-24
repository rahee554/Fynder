# SF-16a round 3: check of the second round of fixes

Reviewed: `24cbc5c` against `81da7a7`, `crates/windows-platform/src/shell` only. Nothing built, no program
started, no network host contacted, no product code changed. The author's tests were read, not run.
"Proved" = a local probe of the Windows functions from PowerShell in a scratch folder; the rest is by reading.

**Nothing found here blocks a public release under docs/SECURITY.md (no High finding is open in this scope).**
Two Medium remainders, N1c and N4b, are small fixes and should go in first.

| Finding | State | Severity now |
| --- | --- | --- |
| H1 / N1 forms 1 and 2 (`%NAME%`, trailing space or dot) | closed | - |
| N1c very long paths are cut by the shell | **new**, proved | Medium |
| N2 preview through a linked parent | closed | - |
| N3 PowerShell `-Command` | closed | - |
| N4a `cmd /c <bare name>` | closed | - |
| N4b bare names inside batch files and nested `cmd` | **open** | Medium |
| N5 `cmd /c` quotes | closed by reading; not run | - |
| N6 Start menu icons | accepted, noted in `icons.rs`; not yet in docs/SECURITY.md | Low |
| L1 trailing dot on bare names | closed | - |
| L8 image type by content | closed | - |
| L9 elevated `wt.exe` | closed | - |
| R1-R3 below | new | Low |

## Open

### N1c. A path over 259 characters is cut, so another file is opened (Medium)
`shell/icons.rs` `extract_icon` (`SHDefExtractIconW`); `shell/mod.rs:164` (`walk`)

- **Proved:** a long path ending in `ffff....ico` that holds plain text gives no icon. After adding files whose
  names are that path cut at 255 to 263 characters, the same call returned an icon: the cut name was opened.
- *Exploit:* a folder on a mounted `.vhdx` holds the ordinary file `<long folder>\ffff....ico` and, under the cut
  name, a symlink to `\\attacker\share\x.ico`. `reach` uses the long form, approves the ordinary file, and the
  shell opens the link. No click. Same condition as N1: a symlink supplied by the attacker. The connection was
  not run.
- **Fix:** when `expands` is set, answer `Away` for 260 or more UTF-16 units including the final NUL, at every
  recursion, so also for the text that is handed on. Nothing is lost: the probe shows that a real icon
  under such a long path is not loaded today either.

### N4b. Batch files still find programs in the target's folder (Medium)
`shell/cmdline.rs:381-384`; no `NoDefaultCurrentDirectoryInExePath` anywhere in the repository

- *Exploit:* the action runs the user's `convert.bat`, which says `ffmpeg -i %1`. It starts in the folder of the
  selected file. An unpacked archive with `clip.mp4` and `ffmpeg.bat` gets its own `ffmpeg.bat` run.
- `cmd /c cmd /c ffmpeg {path}` passes too: only the outer command is resolved.
- **Fix:** `std::env::set_var("NoDefaultCurrentDirectoryInExePath", "1")` first thing in `main`, before threads
  start. This covers both. For elevated programs, which may not inherit it, use the system folder as working
  folder for batch files and `cmd`.

## New, Low

- **R1. PATH for elevated actions** (`cmdline.rs:162-174`, and `:321` for the command after `/c`). A bare name with
  "run as administrator" is taken from any PATH folder: the user's own ones, or one made directly under `C:\`,
  where other local users can often write by default. System32 comes first, so Windows' own names are safe. On
  this PC none of the 18 machine entries is missing or writable by all users. The question before an elevated
  action does show the full command line (`app/src/overlay.rs:453-459`, which also closes L3). *Fix:* for `run_as_admin` demand a
  full path, for the command after `/c` as well.
- **R2. Picture previews refuse `%` without need** (`preview.rs` `shell_may_open`). `My%20Photo.png` and
  `50% off.jpg` are common names and get no picture. **Proved:** `SHParseDisplayName` does not expand `%OS%`, so
  parsing names are taken as they are. *Fix:* drop that check there; `reach(path, false)` already ran. Keep it for
  icons, where an own icon is a small loss.
- **R3. Volumes mounted in a folder** (`mod.rs:203-209`). The link leads to `\\?\Volume{...}`, which counts as
  `Away`: previews say "Not on this PC. Opening it may download it." for local files. *Fix:* accept
  `\\?\Volume{guid}\` when `GetDriveTypeW` on that root is fixed or removable, or at least change the text.

Also: `mklink`, `rd`, `rmdir`, `pushd`, `start`, `call`, `set` and `vol` after `/c` answer "program not found".
Leaving out `start` and `call` is right. Add `rd`, `rmdir`, `mklink`, `pushd` and `vol`, and say "not supported"
for the others. PowerShell with a placeholder also refuses `-Version`, `-InputFormat` and `-WorkingDirectory`;
safe, rarely needed.

## Checked and sound
- **`reach`:** each component is looked at without following; a link's target is checked from its root; `..` is
  resolved as Windows does; names ending in a space or dot are refused at every recursion; the depth is limited.
- **Ordinary users:** local, removable and optical drives and `subst` drives pass. A junctioned Documents folder
  (`C:\Users\x\Documents` to `D:\Docs`) passes; a folder moved through its Location tab is no link at all.
  OneDrive: 170 folders to depth 3 on this PC have the reparse flag but no offline or recall flag, so files that
  are present are shown and online-only files are not downloaded.
- **`cmd /d /s /c "..."`:** `/s` removes exactly the added pair. Switches before `/c` come from a fixed list, so the
  template and argument positions agree. The command is never a placeholder. `" % ! & | < > ^` and line breaks
  are refused in values and in the resolved program. Not run: a real `cmd` on such a line.
- **PowerShell:** short forms, `/`, typographic and double dashes are handled; a bare word before `-File` is
  refused; the script name can not be a placeholder.

## After round 3
Read: `92f8274` (branch `sf-13-parity`). Nothing built or started; "proved" = local probe with scratch files.
**Closed: N1c, N4b, N6, R1, R2, R3 and the word list. No High or Medium is open here; nothing blocks a release.**

- **N1c** closed. **Proved:** the shell loads icons up to 259 characters and none at 260; `reach` stops at 258.
- **N4b** closed for batch files, `cmd` and nested `cmd` as far as the environment is inherited. Setting the
  variable only during the start is **the right decision**: only the started program needs it, and prompts opened
  otherwise stay normal. A custom `cmd /k` action does inherit it; there `.\build.bat` is needed. Acceptable.
- **R1** closed for the program and the command after `/c`. **R2** closed; **proved:** a 290 character name with
  files at every cut name was parsed unshortened, so dropping that check opens no gap for previews.
- **R3** closed: only `Volume{guid}` is accepted and a volume that is not there is `Away`.
- **N6** is now in docs/SECURITY.md.

New, all Low, by reading:
- **S1 `cmdline.rs` `prepare`, elevated batch and `cmd`:** they start in System32, so a relative value points there.
  `cmd /c rd /s /q {name}` as administrator on a project folder named `config` means `System32\config`. *Fix:*
  refuse `{name}` as an argument for elevated batch files and `cmd` (say: use `{path}`).
- **S2 `actions.rs` RunCustom:** for elevated actions `PathOnly` has no use, but stays set while the Windows prompt is
  open; a command prompt opened meanwhile inherits it and other batch actions wait. *Fix:* skip it for `runas`.
- **S3 `service.rs` `tray_message`:** a taskbar that sends version 3 messages passes the icon id, not a position, in
  `wparam`, so the menu opens at (1, 0). *Fix:* use the cursor unless the high word of `lparam` is the icon id.

Tray otherwise correct: no borrow is held while the menu runs, the timer is stopped on each path, and a late newer
message can at most open the launcher twice on the first click, which only shows it again.
