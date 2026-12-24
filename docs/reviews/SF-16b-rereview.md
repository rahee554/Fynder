# SF-16b: security re-review

Reviewed: `96756b7` (sf-13-integration) against round 1 (`SF-16-security.md`, `a5ae8e7`). The reviewer wrote none
of the code. **Everything here is by reading.** Nothing was compiled, started or elevated, and no test was run.
Icons and command-line quoting (H1, L1, L2) are reviewed elsewhere and left out.

**Result: no high or critical finding. Open: 4 medium, 8 low.** The turbo filter does its job. What is open is
around it: the installation, later ACL changes, "Clear history" and settings import.

## Round 1 findings

| # | State | Why |
| --- | --- | --- |
| M1 | Closed | No separate mark any more: names below unlisted folders are dropped before the snapshot is written (`builder.rs:156`). Old snapshots: see N9 |
| M2 | Closed | The last scan command wins (`engine.rs`, `scan`), and nothing depends on who scanned |
| M3 | Closed | The names no longer reach the `.idx` or delta file. Rest risk: see question 1 |
| M4 | **Not closed** | See N1. DLL half closed: `/DEPENDENTLOADFLAG:0x800` (`app/build.rs`) and `SetDefaultDllDirectories` first in the helper (`elevated.rs:272`). The flag in a linked exe was not checked |
| M5 | **Partly** | History stays off when settings are unreadable or damaged. The rest: see N6 |
| L3 | Closed | The question for administrator actions shows the command line (`overlay.rs`, `choose`) |
| L4 | Closed | Protected names are not in the index, so both answers are the same |
| L5 | **Replaced by N2** | The 300 s cache is gone, and so is every later check |
| L6 | Closed | Mapped drives are listed from the letter alone (`volumes.rs`, `remote_drive`) |
| L7 | Closed | Metadata is read only when `preview()` read the file |
| L10 | Closed | Quarantined files are deleted on clear and when history is off at start. Gaps: N3, N8 |
| L11a | Closed | Impossible names are skipped (`elevated.rs`, `decode`) |

## Medium

### N1. The turbo scan still elevates a program that any of the user's programs can replace (M4)
`crates/windows-platform/src/ntfs/elevated.rs:477`, `crates/app/src/settings_ui.rs:185`, `installer/fynder.iss:31-33`

- `exe_is_protected()` has **no caller**. Its comment says that the settings page then recommends the
  installation for all users; the page does not, and the installer offers none (`PrivilegesRequired=lowest`,
  `{localappdata}`, `DisableDirPage=yes`).
- **Scenario:** malware without rights replaces `%LOCALAPPDATA%\Programs\Fynder\fynder.exe` and waits. The user
  presses "Scan now", expects the prompt, confirms, and the malware is administrator. The exe is unsigned, so the
  prompt looks the same.
- **Fix:** refuse in `Core::turbo_scan` when the function returns false, or at least ask first and say why. Offer
  an all-users install (`PrivilegesRequiredOverridesAllowed=dialog`, `{autopf}`). Otherwise the owner has to accept
  the risk in DECISIONS.md.

### N2. Access that is taken away later is never noticed
`crates/windows-platform/src/ntfs/journal.rs:47-48`; `crates/app/src/access.rs` was removed

- `REASONS` leaves out security changes, and the check at display time is gone. With a journal nothing starts a new
  scan by itself.
- **Scenario:** an administrator removes the user's access to `D:\HR`. All names in it stay in results,
  suggestions and the snapshot until someone presses "Rebuild", also after a restart. Round 1 had this for 5
  minutes, now it has no end.
- The names were visible to this user before, so nothing new leaks. But SECURITY.md ("ACL changes invalidate
  permission caches; recheck on display/action") and WINDOWS.md ask for the opposite, and DECISIONS.md ("only holds
  names that this user may list") is not true over time.
- **Fix:** add `USN_REASON_SECURITY_CHANGE` (0x800). `resolve` then deletes children that inherit the change,
  because their parent can no longer be listed. For a changed folder also check whether it can be listed: if not,
  drop its content, if so again, list it. Whether the unprivileged journal reports these records for files that the
  user has just lost has to be tested; a periodic check of folders is the fallback.

### N3. "Clear history" is undone by the next start
`crates/app/src/core.rs:259`, `:304-313`; `crates/windows-platform/src/shell/recent.rs`

- Each start calls `note_opened_files(0)`, which takes the 200 newest entries of Windows' "Recent" folder, whatever
  their age, and saves them to `history.json`.
- **Scenario A:** the user clears the history, sees "History cleared", and restarts. The files and folders opened
  before are back in the suggestions and on the disk.
- **Scenario B:** with the switch off, `after` does not move. When history is switched on again, everything opened
  while it was off is recorded.
- **Fix:** store a "not before" time in `History`. Set it to now on clear and whenever the switch changes, and
  start from the later of it and the newest known entry. While the switch is off, return the current time.

### N4. An imported file can redirect web searches unnoticed
`crates/app/src/settings_ui/model.rs:215` (`adopt`), `crates/launcher-core/src/settings.rs:423`,
`crates/app/src/search.rs:330`, `:417-430`

- Import turns off custom actions and commands, but web keywords arrive enabled and replace the user's list.
- **Scenario:** a shared settings file has keyword `g`, name "Google", address `https://evil.example/?q={query}`.
  The row says "Google: my search / Opens in your browser"; the host is never shown. The first usable keyword also
  serves the "no matches" row, so names of files that were not found go there after one Enter. The import message
  speaks only of commands.
- `file:`, `javascript:` and other schemes are not possible: `is_http_url` and `open_url` both refuse them.
- **Fix:** show the host in the row (`Opens evil.example`). On import, turn off web keywords that differ from both
  the current list and the built-in ones, and say so.

## Low

| # | Where | Finding and scenario | Fix |
| --- | --- | --- | --- |
| N5 | `settings_ui/model.rs:215` | Import also turns history back on, replaces the exclusions (private folders become indexed, their names land in the snapshot) and sets start with Windows, all without a word | Keep the stricter history switch, join the exclusions, keep autostart; or list the changes and ask |
| N6 | `core.rs:110-131`, `:163`, `:619` | Rest of M5. (a) Settings locked for one second at start: history is taken as "off", `purge` is set, and `save_history` empties `history.json` within 10 s. The user loses the history for good, although `load_history` says that the caller must avoid this. (b) Exclusions fall back to the defaults, so excluded folders are indexed and stored. (c) The note is dropped: nobody is told, and after `Corrupt` "off" is saved for good | Purge only if the settings were read; do not scan with default exclusions, or serve no index; `tell` the user |
| N7 | `ntfs/gate.rs:141` | The security id is from the MFT read, the check comes later. An administrator opens one of 1,000 closed folders with the same id in between (Explorer's "Continue" does that): the folder opens and clears all 1,000, and their names are stored. No attack: whoever can change one can change all | If a folder opens, ask a second one of the group. If the answers differ, check each folder of the group |
| N8 | `core.rs:613-627`, `launcher-core/src/persist.rs:114` | (a) A failed save clears `history_dirty`, so the old file stays after "clear" until the next change or start. (b) No lock: the maintenance thread can copy the old history, and rename its file over the cleared one. (c) `.history.json.<pid>.<n>.tmp` left by a crash is never deleted | One lock around copy and write; set dirty again on error; purge the temporary files too |
| N9 | `index-engine/src/base.rs:18`, `engine.rs:533` | A snapshot from a turbo scan of an older build holds protected names. It is loaded as before, and the display check that hid them is gone. Development builds only, as nothing is released | `VERSION = 2` |
| N10 | `ntfs/mod.rs:23` (`is_elevated`, no product caller) | Fynder started as administrator scans and checks with those rights. The names land in the user's own `.idx`, where they stay for the next normal start | When elevated, do not write index files, or refuse to index |
| N11 | `deep/actions.rs:83` | Ctrl+Shift+Enter on 2 to 10 rows starts them all as administrator without a question, one prompt after the other; above 10 the question says "Open N items?" | Ask for more than one and say "as administrator" |
| N12 | `ntfs/elevated.rs:461` | `is_protected` looks at the exe and its folder, not above. If the user may delete children of `D:\Apps`, the whole `D:\Apps\Fynder` can be renamed and replaced | Check `DELETE_CHILD`, `WRITE_DAC` and `WRITE_OWNER` on every folder up to the root |

## Answers

**1. Turbo scan.** Except for N7 no way was found for a hidden name into index, results, snapshot or log.
- *Shared id:* the id covers owner, DACL, label and policy, and the process has one token, so one answer is valid
  for all at one point in time. Eight refusals, only deleted folders, a panic or an error all end as closed. Id 0
  is checked one by one.
- *Nested:* the builder does not go below a closed folder, whatever its children allow. The journal can not add
  them later either: the parent is not in the index, so `State::upsert` drops the entry.
- *Root:* if it can not be listed, the scan is refused before the first entry is read.
- *Hard links:* one entry per name, so only the name in the visible folder stays.
- *Orphans and `$Extend`:* not reachable from the root, so left out.
- *Cancel, error, truncated stream:* the collector is dropped, nothing is published. Errors carry no names.
- *Races:* the journal position is taken before the MFT is read, and later changes are resolved with the user's
  rights. ACL changes are N2 and N7.
- *Names in the memory of the unelevated process:* **acceptable**, for a short time and names only, after UAC
  consent. Another program of the same user can read that memory, and a crash dump may hold it. As long as N1 is
  open that program can get far more, so N1 comes first. Later, the helper could check with the token of the pipe
  server and send only what is allowed. Please record the rest risk in DECISIONS.md.

**2. Helper.** Sound: random name, first and single instance, no remote clients, DACL for the user and
Administrators, client process id checked, server image checked, identification level only, strict letters and pipe
name, no path or command in the arguments. A stranger who connects first only makes the scan fail. The helper ends
when the pipe closes or after 5 to 10 idle minutes. Entry size and count are bounded. The image check does not stop
code injected into a running Fynder, which is the memory question above. Open: N1, N12.

**3. Import.** Nothing runs or elevates: actions and commands arrive disabled, sizes are bounded, UNC folders that
were not there before are left out, device paths are refused. A folder on an already mapped drive letter is taken
over; it can only reach a server that the user connected. Open: N4, N5.

**4. Privacy.** The switch is obeyed by opened items, queries, visited folders and recent files, and checked again
inside the store. Favorites and saved searches stay by design. Excluded folders are not recorded, but entries from
before the exclusion stay in `history.json` (not shown). Open: N3, N6, N8.

**5. Deep search.** Opening more than 10 asks, 100 is the limit; other actions 10,000. Deleting always asks, names
the items, and acts on the items of the question, not on rows that changed since. It is recycle only: a sink
refuses anything that would be deleted for good. A selection that moves with a refresh is matched by file id.
Open: N11.

**6. Second start.** Sound: tag, 32 KB, 64 arguments, UTF-8, same session. The messages can open the launcher,
settings or deep search with a text, or quit; none runs or opens a result. `set_profile` only changes the name of
the mutex and window, and comes from the process' own environment, not from a message. `D:\x` and `D:\x\` count as
two profiles on one data folder (a data risk for testers, not a security one).

## To be settled by running
- `dumpbin /loadconfig` on the release exe: `Dependent Load Flags 0800`; and a start on a clean PC, because
  `VCRUNTIME140.dll` can now come only from System32.
- N2: which journal records an unprivileged reader gets after access was removed.
- A real turbo scan as a standard user with another account's profile, then a search of the `.idx` for a known name.
