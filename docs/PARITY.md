<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Parity checklist

Feature-by-feature check against the Listary feature set, using the code at 96756b7. The baseline is the public Listary pages in docs/REFERENCES.md; it was not re-read for this update.

States:
- **Implemented**: the code path exists. Runtime checks are listed in docs/STATUS.md; "code only" means no Windows run is recorded.
- **Partly**: some of the feature exists; the gap is named.
- **Not**: no code.

Paths are relative to `crates/`.

| Capability | State | Proof (file) | Gap or note |
|---|---|---|---|
| Global activation by double Ctrl | Implemented | `windows-platform/src/input/state.rs`, `input/hook.rs`, `input/hotkey.rs`, `app/src/app.rs` | Code only. SF-19 H2: a second double Ctrl can hide the launcher while keeping the keyboard |
| Configurable shortcuts | Implemented | `app/src/settings_ui/model.rs` (`hotkey_taken`, chords), `launcher-core/src/settings.rs` | Code only |
| Full-screen exclusion | Implemented | `app/src/app.rs` (`disable_in_fullscreen`, `is_fullscreen_foreground`) | Code only |
| File and folder search, fuzzy, prefix, substring | Implemented | `index-engine/src/search.rs`, `search-core/src/matcher.rs` | Fuzzy runs only with fewer than 24 exact hits. Covered by the workspace run at a5ae8e7 |
| Scoped search (drive, folder, quoted path, UNC) | Implemented | `search-core/src/parser.rs` (`scope_token`, `split_abs`) | UNC access rules not checked here |
| Filters: `ext:`, `doc:`, `pic:`, `video:`, `audio:`, `folder:`, `file:` | Implemented | `search-core/src/parser.rs`, `search-core/src/kinds.rs` | |
| `size:`, `date:`/`modified:`/`dm:` | Implemented | `search-core/src/parser.rs` (`size_range`, `date_range`) | Parser tests |
| `recent:`, `fav:`, `app:` | Implemented | `search-core/src/parser.rs`, `app/src/search.rs` (`only`, favorites and recent lists) | |
| Custom filters (user keyword to extensions) | Partly | `search-core/src/parser.rs` (`CustomFilter`) | No settings editor found for custom filters |
| Aliases | Implemented | `launcher-core/src/commands.rs` (`resolve_user`), settings page "Commands & web" | A custom command is an alias for a program, folder or file |
| Web keyword searches | Implemented | `launcher-core/src/web.rs` (`default_keywords`, `resolve`) | |
| Calculator | Implemented | `launcher-core/src/calc.rs` (`evaluate`) | Preview run at a5ae8e7 (calculator worked) |
| Installed apps (Start Menu, registered apps) | Implemented | `windows-platform/src/shell/apps.rs` | Code only |
| Custom commands with explicit execution | Partly | `launcher-core/src/commands.rs` (`resolve_user`), `app/src/exec.rs` (`custom:`) | Confirmation for risky actions is in the deep search prompt; editing UI not checked |
| Open, reveal, copy path | Implemented | `windows-platform/src/shell/actions.rs`, `app/src/deep/actions.rs` | Code only |
| Windows shell context menu | Implemented | `windows-platform/src/shell/context_menu.rs`, `app/src/deep/actions.rs` (`context_menu`) | Added at 82878fb. Not run |
| Recycle Bin delete with confirmation | Implemented | `windows-platform/src/shell/recycle_sink.rs`, `app/src/deep/actions.rs` (prompt, "Cancel" first) | No permanent delete path found |
| Terminal in folder | Implemented | `app/src/exec.rs` ("Open terminal here") | Code only |
| Previews on demand | Implemented | `app/src/preview.rs`, `windows-platform/src/shell/preview.rs` | Alt+P in the launcher. One request at a time since 59fd4b6 (not re-reviewed). Image codecs run in-process (SECURITY.md) |
| Action panel | Implemented | `app/src/overlay.rs`, `app/ui/components/controls.slint` | Preview run at a5ae8e7 |
| History (recent items) | Implemented | `launcher-core/src/history.rs`, `app/src/core.rs` (`clear_history`) | Query history is recorded but nothing reads it (SF-19) |
| Favorites | Partly | `app/src/overlay.rs` (`set_favorite`), `app/src/search.rs` | Set from the action panel; no list view beyond the blank launcher |
| Ranking (match tiers, usage, decay) | Partly | `search-core/src/matcher.rs`, `search-core/src/usage.rs`, `index-engine/src/search.rs` | Files in folders that are in use rank higher (`nearby`); the Explorer bar puts the open folder and drive first |
| Smart recommendations | Partly | blank launcher sections in `app/src/search.rs` | Favorites, recent files, recent folders, apps only |
| Visited folders | Implemented | `app/src/core.rs` (`note_folder`, `record_visit`) | Code only. Rules in docs/DECISIONS.md |
| Pinyin | Not | none | Listed in docs/PRODUCT.md, not built |
| Unicode matching | Implemented | `search-core/src/text.rs` (`fold`) | |
| Indexed NTFS drives | Implemented | `windows-platform/src/ntfs/*`, `index-engine/src/engine.rs` | Walker scan timed at 4.57 million entries (docs/STATUS.md). Turbo scan not run with real elevation |
| Non-NTFS and fallback walk | Implemented | `windows-platform/src/fs/walk.rs`, `fs/watch.rs` | Idle wakeups open (SF-19 M8) |
| Removable drives | Partly | `windows-platform/src/fs/volumes.rs` | Code only; no run recorded |
| Network and UNC folders | Partly | `windows-platform/src/fs/volumes.rs`, `app/src/core.rs` (`folder_root`) | Off by default in the design; SF-16 L6 (opened at start) not checked |
| Custom folders (extra folders) | Partly | `app/src/settings_ui.rs` (folder picker), `app/src/core.rs` | SF-19 M5 fix claimed in 59fd4b6 |
| Exclusions | Implemented | `index-engine/src/rules.rs`, `app/src/settings_ui/model.rs` | |
| Offline and stale markers on results | Implemented | `app/src/item.rs` (`found`) | "Offline" in the launcher, not in the deep search table |
| Priority folders, pause, rebuild per drive | Partly | `index-engine/src/engine.rs`, `app/src/core.rs` (`rebuild`, `rebuild_all`) | SF-19: rebuild can wait forever; a rebuild on a paused volume unpauses it |
| Explorer type-to-search | Partly | `windows-platform/src/input/hook.rs`, `input/state.rs`, `windows-platform/src/explorer/*` | Code only. No run recorded in an Explorer window |
| Quick Switch to Open and Save dialogs | Partly | `app/src/app.rs` (`quick_switch`), `windows-platform/src/explorer/dialogs.rs` | Ctrl+G only while a dialog is in front. No run recorded |
| Ctrl+G explicit navigation | Partly | `app/src/app.rs`, `explorer/dialogs.rs` | As Quick Switch |
| Recent and favorite folders | Partly | visited folders (`app/src/core.rs`), `launcher-core` history | No folder bookmark list |
| Folder shortcuts (bookmarks) | Not | none | |
| Tray: launch, deep search, status, pause, settings, exit | Implemented | `windows-platform/src/input/tray.rs`, `input/service.rs` (`TaskbarCreated`) | Code only |
| Start with Windows | Implemented | `windows-platform/src/input/window.rs` (`set_autostart`), installer Run key | Code only |
| Single instance per user | Implemented | `windows-platform/src/input/instance.rs` (`CreateMutexW`) | Code only |
| Widget (small movable search entry) | Implemented | `app/src/widget.rs`, `app/ui/windows/widget.slint` | Disabled by default. Code only |
| Deep search window (resizable, columns, filters) | Partly | `app/src/deep.rs`, `app/ui/windows/deep-search.slint`, `app/src/deep/*` | Merged at 82878fb; not run. Filter list is the built-in set |
| Multi-select | Implemented | `app/src/deep/selection.rs` | Code only |
| Sortable columns | Implemented | `app/src/deep/model.rs`, `app/ui/windows/deep-search.slint` (`sort-by`) | Code only |
| Saved searches | Implemented | `app/src/deep/query.rs` (`parse_saved`, `write_saved`), `app/src/deep/actions.rs` | Shown as chips in deep search |
| Settings window | Implemented | `app/src/settings_ui.rs`, `app/src/settings_ui/model.rs`, `app/ui/windows/settings.slint` | Code only; SF-19 found many stubs at a5ae8e7, later merges are not re-checked |
| Settings import and export | Partly | `app/src/settings_ui.rs` (`export`, `import`) | Code only; no credentials are stored |
| Light, dark, accent, font scale | Implemented | `app/ui/theme.slint`, `settings.slint` | Contrast checks in docs/UI.md. Preview run at a5ae8e7 |
| Launcher position (drag) | Implemented | `app/src/app.rs` (`launcher_moved`), `app/ui/windows/launcher.slint` | Drag it at the logo or the footer. Dropping it near the usual place resets it |
| Quick drive selection | Implemented | `search-core/src/parser.rs` (`scope_token`), `app/src/search.rs` (`files`) | Typing `E:` lists the drive, `E: name` searches it |
| Portable mode | Implemented | `app/src/main.rs` (`own_data_folder`) | A folder `fynder-data` next to the program, or the `FYNDER_DATA` variable |
| Full-text content search | Not | none | Out of scope (docs/PRODUCT.md) |
| Clipboard history, AI, plugin marketplace | Not | none | Out of scope (docs/PRODUCT.md) |

## Known gaps (plain)
1. Pinyin matching: not built.
2. Folder bookmarks as a list of their own: not built. Favorites hold folders too.
3. Parts of the Explorer integration (type-to-search, Quick Switch, Ctrl+G) have no Windows run recorded.
