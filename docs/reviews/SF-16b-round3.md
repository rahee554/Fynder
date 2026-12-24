# SF-16b: security review, round 3

Checks the fixes for `SF-16b-rereview.md`. **By reading only**: nothing was compiled, started or tested here; test
results named below are the authors' statements. Icons and command-line quoting are reviewed elsewhere.

Read: `14805d3` (index and NTFS), `9b8c972` (app, installer, documents), `e6a47f5` (import). `9b8c972` contains
**neither** of the other two, so the merged result was not reviewed.

**Result: all 4 medium findings are fixed. 6 low findings are open. No high, critical or medium finding is left.**

| # | State | Why |
| --- | --- | --- |
| N1 | Closed | `can_turbo` needs `exe_is_protected()`, and `turbo_scan` checks it again before the prompt. The installer offers "for all users" in `{autopf}`. Recorded in DECISIONS.md |
| N2 | Closed, rest R1 | Security changes are read. Children below a folder that was closed are removed, also when it is the folder's own right (`Change::Listing`). Regained access lists it again with the user's own rights |
| N3 | Closed | `seen_until` is stored, set on clear and on every change of the switch, and moves on while history is off |
| N4 | Closed, rest R2 | Both web rows and the settings list show the host, read correctly behind `user@`. New and changed keywords arrive off |
| N5 | Closed | History switch and autostart stay, exclusions are joined, and the message says so |
| N6 | Closed for a locked file, rest R3 | Nothing is indexed or saved in that session, and the user is told |
| N7 | Closed, rest R4 | Two folders must open; if answers differ, every folder of the group is checked |
| N8 | Closed | One lock around copy and write, a failed save is tried again, abandoned temporary files are purged |
| N9 | Closed | Snapshot version 2; the old snapshot and its delta are removed |
| N10 | Closed | A process raised by UAC refuses scan, poll, folder listing and turbo scan; if the token can not be read it counts as raised. With UAC off all programs have those rights, so allowing it there is right |
| N11 | Closed | More than one item as administrator asks, and the question says so |
| N12 | Closed | All folders up to the drive root are checked |

## Open, all low

| # | Where | Finding | Fix |
| --- | --- | --- | --- |
| R1 | `ntfs/journal.rs:128` (`14805d3`) | An ACL change on the drive root itself is skipped, as the author says. Entries that inherit it get their own records and go, but folders with their own rights stay in the index, also after a restart | Try to open the root for listing at load and now and then; if refused, drop the content |
| R2 | `settings_ui/model.rs:248` (`e6a47f5`) | "Unchanged" compares the addresses but not whether the keyword is on. **Importing the same file twice turns the redirected keyword on:** the first import stores it switched off, the second finds it unchanged and keeps `enabled` from the file. It also turns on a keyword that the user had switched off. The host is still shown in the row | For a match, `k.enabled &= c.enabled` |
| R3 | `core.rs:612-619`, `:649-662` (`9b8c972`) | (a) Damaged settings: `record_open` sets `history_dirty` even with history off, so the first opened item still overwrites the old history with an empty one. (b) Locked settings: "Clear history" reports success, but `save_history` returns at once and the old file comes back at the next start | (a) Mark dirty only when something was recorded. (b) Let an explicit clear write, or say that it was not possible |
| R4 | `ntfs/gate.rs:153` (`14805d3`) | The two folders asked first are neighbours in the MFT. If an administrator opens a parent with its child during the scan, both open and clear the whole group; the journal later repairs only the opened ones | Ask the first, the middle and the last of the group |
| R5 | `installer/fynder.iss`, `OfferDataRemoval` (`9b8c972`) | New with "for all users": the uninstaller runs as administrator and deletes `{localappdata}\Fynder`. With another administrator's password that is the wrong profile, and it is a privileged delete in a folder that the user's programs control | Skip it when `IsAdminInstallMode` and name the folder instead |
| R6 | `core.rs:323-331` (`9b8c972`) | If the user clears the history while the recent list is being read (up to 200 shortcuts), the rest of the list is still recorded | Compare `seen_until` under the lock before each entry |

The comment on wait and wake-up in `ntfs/mod.rs` holds: a pending request is always cancelled and waited for before
its buffers go, also when the wait fails. Folder drives without a journal notice ACL changes at the next start.

## Release

No finding here blocks a public release by the rule in SECURITY.md (high and critical block). Before it:
1. Merge `14805d3` and `e6a47f5`: without them N2, N5, N7, N9, N10, N12 and the import half of N4 are **open** in
   `sf-13-integration`. Run the tests on the merged state.
2. Fix R2, one line.
3. Run the virtual machine checklist in PACKAGING.md, which is marked "not yet run", now with both kinds of
   installation. Check `Dependent Load Flags 0800` in the release exe, a start without the VC runtime installed, and
   one real turbo scan with another account's profile, searching the `.idx` for a known name.
