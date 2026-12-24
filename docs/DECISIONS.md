<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="28"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Decision log
- Product name: **Fynder** (owner decision, 2026-12-24; formerly the working name "SwiftFind").
- Windows x64 first, ARM64 later.
- Native Slint, no browser UI.
- Local metadata search, no content indexing or AI in initial scope.
- Safe development permissions; no automatic elevation.
- Storage engine to be selected by benchmark.
- All performance numbers are targets until measured.

## 2026-12-24 — architecture lock (SF-01)
- **Index storage:** own format, not SQLite/redb. Per volume one immutable memory-mapped snapshot (struct of arrays, folder pre-order) plus a small in-memory delta with tombstones; compaction rewrites the snapshot in the background. Start-up maps the file and can search at once; idle pages can be dropped by the OS. Pre-order makes a folder subtree one contiguous record range, so `E:\Projects x` scans only that range.
- **Matching:** SIMD substring scan over a length-preserving case-folded name blob; no n-gram index until a benchmark shows the need. Fuzzy only runs when substring results do not fill the page, prefiltered by a 32-bit character mask.
- **First index without admin:** parallel directory walk that reads NTFS file ids, then unprivileged USN journal reads for live updates. **Optional turbo scan:** the user explicitly presses a button, one UAC prompt starts a short-lived elevated copy of our exe that reads the MFT and streams entries over a named pipe restricted to the user. No service, nothing elevated stays resident, no silent elevation.
- **Access checks:** results are checked against the user's own access when shown; entries that can not be verified are omitted.
- **UI renderer:** Slint software renderer. A GPU context costs far more memory than a 620 px launcher is worth.
- **Type-to-search:** a low-level keyboard hook swallows a key only when a file list in Explorer, the desktop or a standard file dialog has keyboard focus. Nothing typed elsewhere is read into a buffer, stored or logged.
- **Settings:** JSON in the per-user data folder. No TOML dependency.
- **Builds:** `CARGO_TARGET_DIR` and `CARGO_HOME` live in the machine's shared Rust root (`Z:\RUST`); scripts honour `RUST_SHARED_ROOT` and fall back to cargo defaults.
- **Slint licence:** GPLv3, royalty-free (needs attribution in the About page) or commercial. The About page shows the attribution; the owner picks the licence before public release.

## 2026-12-24: integration (SF-13)
- **Explorer bar order (owner decision):** in a folder or drive, results come in the order this folder, this drive, other drives, with at least two rows for every section that has something. On the desktop, in This PC and in Home all drives are searched alike. A place typed into the query (`D: report`) wins over the place on screen.
- **Visited folders (owner decision):** Fynder remembers the folder in the front Explorer window once it has been there for about two seconds, and takes over the "recently used" list that Windows keeps. Both only for items that are in the index, stored on this PC, and off when the history switch is off. A visit counts 0.3 of an open; items directly inside a visited folder get up to 300 points. No extra hook: the existing 2-second maintenance tick compares the front window's title.
- **Ctrl+Enter (owner decision):** always shows the location of the selected row, also when Enter is set to select instead of open.
- **Tab:** goes into a folder (the scope becomes that folder) or completes the text; Right or Ctrl+O opens the actions.
- **Dangerous actions** (recycle, run as administrator from a custom action, shut down, restart, sign out) ask first. "Cancel" is preselected, so a second Enter by accident does nothing.
- **Quick Switch (Ctrl+G)** is only registered while a file dialog is in front, so other programs keep the shortcut.
- **Turbo scan** starts one elevated helper with one UAC prompt for all drives. Volumes read that way are marked until a normal rebuild has finished, and names from them are shown only after Fynder has checked that this user may list the folder and all its parents.
- **Change journal without admin** gives no names (Windows blanks them), so changed records are resolved by file id with the user's own rights.
- **Calculator:** units are 1024 based, trigonometry is in radians, `log` is base 10, `a+b%` adds b percent of a.
- **Ranking:** apps get 500 points over files, less than the gap between two match tiers. Usage adds at most what one tier is worth, and a pick for the same query counts more than frequency.
- **Licence:** MIT for our code by default; the owner can change it before the first release.
