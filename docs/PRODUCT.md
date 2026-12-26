<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Product scope
Fynder: Windows 10 22H2/11 x64 first, ARM64 after validation. Offline-first; no account or telemetry by default. Simple install, index permitted local drives automatically (the drive that holds Windows only when switched on, its personal folders always; the folders the user stays in in the background; see DECISIONS 2026-12-26), launch with double Ctrl. No full-text OCR, AI, automation platform, clipboard history or plugin marketplace in initial scope. Search metadata not document contents. No file manager replacement.
## Required feature parity and additions
- Launcher: files, folders, installed apps (Start Menu links, registered apps), configurable aliases, web keyword searches, custom commands with explicit execution, history, favorites, smart recommendations, fuzzy abbreviation/substring/prefix, Unicode and optional Pinyin, keyboard/mouse actions, configurable shortcuts and full-screen exclusions.
- Deep search: separate resizable window, multi-select, sortable name/path/size/date/type columns, filters and custom filters, advanced syntax, saved searches, file previews on demand, native context menu, open, reveal, copy path, copy/cut, recycle-bin delete, custom actions. Support multiple windows where useful. No silent permanent deletion.
- Indexing: fixed NTFS drives, optional removable drives, non-NTFS fallback, network/UNC and custom folders, local cloud sync placeholders without downloading, exclusions, priority folders, pause/resume/rebuild per scope, clear history. Offline network status and stale markers. Do not index inaccessible locations or bypass ACLs.
- Explorer: type-to-search in supported file lists, current directory scope, Quick Switch between active Explorer location and standard Open/Save dialogs, Ctrl+G, recent/favorite folders, folder navigation, configurable app exclusions. Never inject into other processes or capture text in unrelated controls. Custom dialog compatibility is best effort and documented.
- Tray: launch, deep search, index status, pause/resume, settings, exit; restore icon after Explorer restart. Startup opt-in, single instance per user, portable option if practical.
- Optional mini desktop widget: small movable search entry, hide/show, position persistence, monitor-aware, disabled by default; same backend as launcher; no continuous polling.
- Small productivity additions: folder shortcuts, calculator with safe parser, copy paths, quick terminal in selected folder, recent locations, quick drive selection. Do not add a system optimizer, task manager or broad automation.
- Preferences: light/dark/system, accent, font scaling, shortcuts, indexing, exclusions, history and privacy; import/export settings without credentials; multilingual-ready.
