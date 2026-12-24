# SF-16a: security re-review of the round 1 fixes

Reviewed: `81da7a7` against `75b41e3` (`shell/{icons,cmdline,actions,commands,preview}.rs`), with the callers on
`sf-13-integration` (`96756b7`), where the same code is merged. Independent reviewer; no product code changed,
nothing built, no program started, no network host contacted. The author's 119 tests were not run again.

"Proved" = a local probe of the Windows functions from PowerShell with files in a scratch folder.
"By reading" = not executed.

**Verdict on H1: the reported attacks are closed, but "never" is not reached.** What is left (N1) needs a
symbolic link supplied by the attacker, so it drops from High to Medium. By docs/SECURITY.md it no longer
blocks a release. It gives the same leak without a click and the fix is a few lines, so it should go in
before release.

| Finding | State | Severity now |
| --- | --- | --- |
| H1 remote icon | reported forms closed; remainder is N1 | Medium |
| L1 batch file by typed extension | closed for full paths, open for bare names | Low |
| L2 `, ; =` in batch arguments | closed for batch files, partly for `cmd` (N5) | Low |
| L8 image decoding in process | accepted and documented; the type list does not limit the codecs | Low |
| L9 `%SystemRoot%` | closed; `wt.exe` remainder | Low |
| L11b `COM¹` and the like | closed | - |
| N1 checked path is not the opened path | new | Medium |
| N2 preview follows a linked parent folder | new (older code) | Medium |
| N3 PowerShell `-File` rule can be passed by `-Command` | new (older code) | Medium |
| N4 `cmd` looks in the target's folder first | new (older code) | Medium |
| N5 `cmd /c` drops the outer quotes | new (older code) | Low |
| N6 AppsFolder icons unchecked | declared gap, acceptable | Low |

## H1 in detail

Closed, by reading unless noted:
- `.url`, `.website`, `.scf`, `.library-ms`: `IconKey::for_file` sends them to the type icon
  (`icons.rs:408`, `:194`). Folders never reach `desktop.ini` (`:561`, `:359`).
- `.lnk`: target and icon location are both read, expanded and checked before use (`:263-312`). Fynder extracts
  the exact string it checked and never asks the shell for the shortcut's own icon.
- UNC, `//host/share`, `\\?\UNC\`, `\\.\`, `\\?\GLOBALROOT`, `\\?\Volume{}` and `\??\` are refused before
  anything is opened: no drive letter, or not absolute (`mod.rs:114`, `icons.rs:207`).
- Mapped drives: `DRIVE_REMOTE` is refused. Unknown and missing letters too.
- Junctions, symlinks and mount points in ancestors: walked one by one without following, up to 8 links.
  Reparse points that std can not read are refused.
- A `.lnk` or `.url` named as icon *file*: `SHDefExtractIconW` does not follow it. **Proved.**
- The type icon call uses relative names (`file.lnk`, `folder`). With a hostile `file.lnk`, `file.url` and
  `folder\desktop.ini` in the current directory it still gave the type icon. **Proved.**
- Race between check and use: needs a process that already runs as the user. Accepted.

### N1. The path that is checked is not always the path that is opened (Medium)
`shell/icons.rs:205-240` (`local_walk`), `:315-326` (`extract_icon`)

1. **Variables are expanded a second time.** `SHDefExtractIconW` expands `%NAME%` itself. **Proved:** asked for
   `...\%OS%\m.ico`, where only `...\Windows_NT\m.ico` existed, it returned the icon.
   *Exploit:* a folder holds `%OS%\x.ico` (an ordinary file) and `Windows_NT`, a symlink to
   `\\attacker\share`. The row for `x.ico` appears; the walk approves the ordinary folder `%OS%`; the shell
   opens `Windows_NT\x.ico`, so `\\attacker\share\x.ico`. No click, no shortcut and no known path needed.
2. **Trailing spaces and dots.** `symlink_metadata("E:\a ")` looks at `E:\a`, because Windows trims the *end* of
   a path. `E:\a \x.ico` opens the real folder `a `, because it does not trim the middle. **Proved** for `evil `
   and `evil..`: the step reported the attributes of the plain folder, the child was found in the other one.
   *Exploit:* `E:\a` is a folder, `E:\a ` a symlink to the server, and a `.lnk` names the icon `E:\a \x.ico`.
   Even the walk's own next `symlink_metadata` makes the contact.

- **Condition:** a symlink written for the attacker. Two ways: `git clone` with symlinks on (Developer Mode), for
  form 1; or a mounted `.vhdx` or NTFS stick, for both. A mounted `.vhdx` is expected to report `DRIVE_FIXED`,
  which `core.rs` `wants` indexes without asking. Local-to-remote links are followed on this PC
  (`SymlinkLocalToRemoteEvaluation` = 1).
- **Not run:** the connection to a server and the full chain through Fynder.
- **Fix:** in `local_walk`, at every recursion, refuse a path containing `%` and any component ending in a
  space or a dot. `actions.rs:156` (`check_path`) already has the second rule. Add both cases to
  `shortcuts_that_lead_away_are_generic`.

### N2. The preview checks only the last link (Medium)
`shell/mod.rs:144` (`needs_network`), used at `shell/preview.rs:190`

- *Exploit:* a cloned repository has `readme.txt -> d\x.txt` and `d -> \\attacker\share`. With the preview pane
  open and that row selected, `needs_network` resolves the first link and calls `symlink_metadata` on
  `...\d\x.txt`. This follows `d` to the server. By reading; same condition as N1 plus an open pane.
- **Fix:** use the ancestor walk of `icons.rs` (with the N1 fix) for both.

### N6. Start menu apps get their icon from the shell (Low, acceptable)
`shell/icons.rs:376-383`

- A shortcut in the Start menu with the icon `\\host\x.ico` is loaded by the shell when its app row appears.
- **Judgement: no fix needed for release.** Writing there needs the user's rights (or administrator rights for
  the common menu). Whoever can write there can also write to `Programs\Startup` below it and run code at the
  next logon, so the leak gives them nothing new. Files that arrive by download, archive or share do not land
  there by themselves, and Windows' own Start menu shows the same shortcuts.
- **But** the rule at `icons.rs:3` ("must never contact another computer") is then not true as written. Name
  the exception there and in docs/SECURITY.md. If it is to be closed: for entries with `AppEntry::path`, run
  `read_shortcut` first and use the `exe` type icon when it gives `Generic` for a remote path.

### Third-party code through icons
Files are read as data, so no handler is asked about a file. Whether the type icon call can load a third-party
`IconHandler` class for its extension was not settled; it needs a run with such a program installed and a
module list. Low: that code was installed by the user, and it gets no path to a hostile file.

## Command lines

**Sound, by reading:** batch files get every argument in quotes, and `" % ! & | < > ^` and line breaks are
refused in arguments and in the program path, which covers the BatBadBut class. Trailing backslashes are
doubled. Template words such as `/c` stay bare and substituted values are quoted (`cmdline.rs:217-241`). The
comment at `:223` is not exact: a file named `type` equals the word `type` and stays bare. This is harmless,
because only letters, digits and `/\:.-_` pass.

### N3. `-Command` passes the PowerShell guard (Medium)
`shell/cmdline.rs:203-210`

- The rule asks only that some `-File` comes before the first placeholder. `-File` is also a switch of
  `Get-ChildItem`.
- *Exploit:* action `powershell -Command Get-ChildItem -File -Path {path}`, run on a folder named `a;calc`. The
  guard passes (`-File` at 2, `{path}` at 4), the name has no space so it is not quoted, and PowerShell runs
  `calc`. By reading.
- **Fix:** accept only when every word before `-File` is a known harmless switch (`-NoProfile`,
  `-ExecutionPolicy <x>`, `-NonInteractive`, `-NoLogo`, `-WindowStyle <x>`, `-STA`).

### N4. `cmd` and batch files find programs in the target's folder (Medium)
`shell/cmdline.rs:282-285`, `:147`

- Without a working folder, which is what `exec.rs` `from_stored` always passes, the command starts in the folder of the target. `cmd` looks there
  before `PATH`. `resolve_program` avoids this for the first program only.
- *Exploit:* action `cmd /c ffmpeg -i {path}`. An unpacked archive holds `clip.mp4` and `ffmpeg.bat`. Running the
  action on the clip runs the archive's `ffmpeg.bat`. The same goes for a bare name inside the user's own batch
  file. By reading.
- **Fix:** set `NoDefaultCurrentDirectoryInExePath=1` in Fynder's environment at start; children inherit it.

### N5. `cmd /c` drops the outer quotes (Low)
`shell/cmdline.rs:217-241`

- If the text after `/c` starts with a quote and is not exactly one quoted program, `cmd` removes the first and
  the last quote. `/c {path} {name}` or `/c "C:\Program Files\t\t.exe" {path}` then breaks at the first space or
  comma: the first runs `C:\dl\run` for `C:\dl\run me.txt`, so a `run.bat` beside it. `&`, `|` and the like stay
  refused, so no text can be injected. The second simply never works, and the template can not express a cure.
  By the documented rule (`cmd /?`), not run.
- **Fix:** for `cmd`, put one more pair of quotes around everything after `/c` or `/k` and add `/s` (and `/d`,
  against AutoRun).

### L1 remainder (Low)
`shell/cmdline.rs:162-173`

- A full path loses trailing dots, a bare name does not. `run.bat.` with `run.bat` on `PATH`: `is_file` is true,
  the returned name ends in a dot, so the batch rules are skipped. Whether ShellExecute then runs it was not
  settled; it needs a run.
- **Fix:** trim the bare name in the same way.

## Other round 1 findings
- **L8** `shell/preview.rs:18`, `:201-203`: accepted and documented, as round 1 allowed. But the list looks at the
  name only, and Windows' picture codecs are chosen by content, so a TIFF named `a.png` probably still reaches
  the TIFF codec (not run). Compare the first bytes with the type, or soften the comment. Limits hold: 32 MB
  file, 512 pixel result, 4096 pixel bitmap.
- **L9** `shell/commands.rs:44`: `GetSystemDirectoryW`, closed. `actions.rs:688` still takes the path of `wt.exe`
  from `%LOCALAPPDATA%` for the elevated terminal. The folder is the user's own in any case and Windows
  prompts. Low; prefer the system PowerShell when elevating.
- **L11b** `shell/actions.rs:185`: closed; the superscript digits are compared as characters.
