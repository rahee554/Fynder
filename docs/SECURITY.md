<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="28"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Security and privacy

Checked against the code at 96756b7. The security review of round 1 (`docs/reviews/SF-16-security.md`, at a5ae8e7) found 1 high and 5 medium findings. Fixes are named in commit messages but were not re-reviewed. Under the rules below, a high finding blocks release until a second review passes. So **no release is cleared**.

## Rules in force
- Least privilege. Per-user data. No telemetry, no account, no network listener, no credential storage.
- No general key logging and no clipboard collection. The keyboard hook reads keys only to start type-to-search in a file list, the desktop or a file dialog; other keys are not stored (DECISIONS).
- Names in folders the user may not list never reach the index. The normal scan uses the user's rights. The turbo scan drops such names before they are stored (`ntfs/gate.rs`, `index-engine/src/builder.rs`).
- No silent elevation. The turbo scan asks once through UAC; the elevated copy exits after its scan.
- Named pipes of the turbo scan carry an ACL for the current user and Built-in Administrators only (`ntfs/elevated.rs`, SDDL `D:P(A;;GA;;;<user>)(A;;GA;;;BA)`).
- Paths and arguments are passed as typed arguments, not through a shell string. Batch files are quoted (commit 81da7a7).
- Recycle Bin for delete, with a confirmation that says "Cancel" first (`app/src/deep/actions.rs`). No permanent delete path was found.
- Icons and previews are not fetched from another computer (commit 81da7a7 and `shell/icons.rs`).
- Custom commands and custom actions need user configuration. Dangerous actions (recycle, run as administrator, shut down, restart, sign out) ask first (DECISIONS).

## Changed from the earlier text of this page
- Access is **not** checked when results are shown. The earlier rule "recheck on display and action, fail closed" was replaced by the gate at index time (DECISIONS, SF-13). At action time the app checks only that the target is still a file or a folder.
- ACL changes: the code read for this page found no re-check of listing rights after a scan. SF-16 L5 (answers cached for 300 s) went away when `access.rs` was deleted.
- The pipe design uses a random base name and one pipe per volume (`ntfs/elevated.rs` header).

## Review status
| Finding (SF-16 round 1) | Claimed fix | Status |
|---|---|---|
| H1 a result makes Windows log on to a remote server (icon path) | 81da7a7 "no remote icon reads" | Fix committed, not re-reviewed |
| M1 protected-name mark fails open | 2f6e5d0 "protected names never reach the index, elevation checks" | Fix committed, not re-reviewed |
| M2 rebuild after turbo scan turns access checks off | 2f6e5d0 "elevation checks" | Fix committed, not re-reviewed |
| M3 protected names readable in index files | 4b2c8e5 "keep unlistable names out of the index" | Fix committed, not re-reviewed |
| M4 turbo scan elevates a program that user programs can replace | 4b2c8e5 "harden the elevated helper"; 96756b7 "load DLLs from System32 only" | Fix committed, not re-reviewed |
| M5 settings that cannot be read switch history on | 2f6e5d0 "history cleanup", 4b2c8e5 "purge old history" | Fix committed, not re-reviewed |
| L1 batch extension check | 81da7a7 "safe batch quoting" | Fix committed, not re-reviewed |
| L2 `,` `;` `=` not quoted in batch args | 81da7a7 "safe batch quoting" | Fix committed, not re-reviewed |
| L3 command line not shown in the administrator question | none found | Open |
| L4 folder existence leak ("No matches" vs "not in the index") | none found | Open |
| L5 access answers kept 300 s | `app/src/access.rs` deleted in f8c6336 | Resolved by removal |
| L6 network drives opened at start | none found | Open |
| L7 `symlink_metadata` on remote paths | none found | Open |
| L8 image codecs run in-process | none; documented here | Open (accepted risk until isolated) |
| L9 system folder from `%SystemRoot%` | 81da7a7 "real system folder" | Fix committed, not re-reviewed |
| L10 history corrupt files left behind | 4b2c8e5 "purge old history" | Fix committed, not re-reviewed |
| L11 `/` in a name fails turbo scan; reserved names `COM¹` `LPT¹` accepted | 81da7a7 "reserved names" | Fix committed, not re-reviewed |

The correctness review (`docs/reviews/SF-19-correctness.md`) is not a security review. It found no security issue of its own but reported correctness problems that can affect privacy, for example a window that keeps the keyboard (M2).

## Still needed before release
- Security review round 2 of the fixes above, on a later commit.
- Code signing: the installer and zip are not signed (docs/PACKAGING.md).
- Fuzzing of the journal, the parser and the pipe stream (docs/PRODUCT.md and docs/SECURITY.md targets): not done.
- Tests on malicious file names, UNC, reparse points, ACL changes on a Windows VM: not run.

## Dependencies
Check licences and advisories before any new dependency. No dependency audit is recorded in this repository.
