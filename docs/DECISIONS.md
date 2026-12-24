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
