# Parity checklist

Checked against the code at {{COMMIT}}. Baseline: the public Listary pages in docs/REFERENCES.md.

States: **Implemented** (code path exists; "live" if run on Windows as in docs/STATUS.md), **Partly** (named gap), **Not** (no code).

| Capability | State | Proof (crates/) | Gap or note |
|---|---|---|---|
| Activation by double Ctrl | Implemented | `windows-platform/src/input/state.rs`, `input/hook.rs` | Not run live |
| Configurable shortcuts | Implemented | `app/src/settings_ui/model.rs`, `launcher-core/src/settings.rs` | Settings window run live |
| Full-screen exclusion | Implemented | `app/src/app.rs` (`disable_in_fullscreen`) | Not run live |
| File and folder search (fuzzy, prefix, substring) | Implemented | `index-engine/src/search.rs`, `search-core/src/matcher.rs` | Live: typing and highlights |
| Scoped search (drive, folder, quoted path, UNC) | Implemented | `search-core/src/parser.rs` | Parser tests |
| Filters `ext:`, `doc:`, `pic:`, `video:`, `audio:`, `folder:`, `file:` | Implemented | `search-core/src/parser.rs`, `kinds.rs` | |
| `size:`, `date:` / `modified:` / `dm:` | Implemented | `search-core/src/parser.rs` | Parser tests |
| `recent:`, `fav:`, `app:` | Implemented | `search-core/src/parser.rs`, `app/src/search.rs` | |
| Custom filters | Partly | `search-core/src/parser.rs` (`CustomFilter`) | No editor found |
| Aliases | Not | none | Web keywords exist |
| Web keyword searches | Implemented | `launcher-core/src/web.rs` | |
| Calculator | Implemented | `launcher-core/src/calc.rs` | Live at a5ae8e7 |
| Installed apps | Implemented | `windows-platform/src/shell/apps.rs` | |
| Custom commands with explicit execution | Partly | `launcher-core/src/commands.rs`, `app/src/exec.rs` | Editor and confirmations not all run |
| Open, reveal, copy path | Implemented | `windows-platform/src/shell/actions.rs`, `app/src/deep/actions.rs` | Deep search run live (typing) |
| Windows shell context menu | Implemented | `windows-platform/src/shell/context_menu.rs`, `app/src/deep/actions.rs` | Not run live |
| Recycle Bin delete with confirmation | Implemented | `windows-platform/src/shell/recycle_sink.rs`, `app/src/deep/actions.rs` | Cancel is the default; no permanent delete |
| Terminal in folder | Implemented | `app/src/exec.rs` | Not run live |
| Previews on demand | Implemented | `app/src/preview.rs`, `windows-platform/src/shell/preview.rs` | Image codecs run in-process (SECURITY.md) |
| Action panel | Implemented | `app/src/overlay.rs`, `app/ui/components/controls.slint` | Live at a5ae8e7 |
| History | Implemented | `launcher-core/src/history.rs`, `app/src/core.rs` | Query history recorded, not read |
| Favorites | Partly | `app/src/overlay.rs` (`set_favorite`), `app/src/search.rs` | Set from the action panel only |
| Ranking | Partly | `search-core/src/matcher.rs`, `usage.rs`, `index-engine/src/search.rs` | No Explorer-context or proximity boost |
| Recommendations | Partly | blank launcher sections, `app/src/search.rs` | Favorites, recent files and folders, apps |
| Visited folders | Implemented | `app/src/core.rs` (`note_folder`, `record_visit`) | Not run live |
| Pinyin | Not | none | Not built |
| Unicode matching | Implemented | `search-core/src/text.rs` | |
| Indexed NTFS drives | Implemented | `windows-platform/src/ntfs/*`, `index-engine/src/engine.rs` | Walker timed; turbo scan not run elevated |
| Non-NTFS fallback walk | Implemented | `windows-platform/src/fs/walk.rs`, `fs/watch.rs` | |
| Removable drives | Partly | `windows-platform/src/fs/volumes.rs` | Not run |
| Network and UNC folders | Partly | `windows-platform/src/fs/volumes.rs`, `app/src/core.rs` | Offline folder not searchable after restart (SF-19 M5) |
| Extra folders | Partly | `app/src/settings_ui.rs`, `app/src/core.rs` | Folder picker not run live |
| Exclusions | Implemented | `index-engine/src/rules.rs`, `app/src/settings_ui/model.rs` | Settings run live |
| Offline and stale markers | Partly | explorer bar offline mark, commit a38b67c | Launcher markers not built |
| Priority folders, pause, rebuild per drive | Partly | `index-engine/src/engine.rs`, `app/src/core.rs` | Not run live |
| Explorer type-to-search | Partly | `windows-platform/src/input/hook.rs`, `input/state.rs`, `windows-platform/src/explorer/*` | Not run on Windows |
| Quick Switch to Open and Save dialogs | Partly | `app/src/app.rs` (`quick_switch`), `windows-platform/src/explorer/dialogs.rs` | Not run in real dialogs |
| Ctrl+G | Partly | `app/src/app.rs`, `explorer/dialogs.rs` | As Quick Switch |
| Recent and favorite folders | Partly | `app/src/core.rs`, `launcher-core` history | No bookmark list |
| Folder bookmarks | Not | none | |
| Tray menu | Implemented | `windows-platform/src/input/tray.rs`, `input/service.rs` | Live run |
| Start with Windows | Implemented | `windows-platform/src/input/window.rs` (`set_autostart`), installer | Not run live |
| Single instance | Implemented | `windows-platform/src/input/instance.rs` | Live: second start shows launcher |
| Widget | Implemented | `app/src/widget.rs`, `app/ui/windows/widget.slint` | Off by default; not run live |
| Deep search window | Implemented | `app/src/deep.rs`, `app/src/deep/*`, `app/ui/windows/deep-search.slint` | Live: Ctrl+F and typing |
| Multi-select | Implemented | `app/src/deep/selection.rs` | Not run live |
| Sortable columns | Implemented | `app/src/deep/model.rs`, `deep-search.slint` | Not run live |
| Saved searches | Implemented | `app/src/deep/actions.rs`, `app/src/deep/query.rs` | Save and remove; removal fixed in 18fa02d |
| Settings window | Implemented | `app/src/settings_ui.rs`, `app/ui/windows/settings.slint` | Live: nine pages |
| Settings import and export | Partly | `app/src/settings_ui.rs` | Not run live; SF-16b R2 open |
| Light, dark, accent, font scale | Implemented | `app/ui/theme.slint` | Renders reviewed (SF-07) |
| Launcher position (drag) | Not | `launcher_position` is read in `app/src/app.rs`, never written | |
| Quick drive selection | Not | none | |
| Portable mode | Partly | `app/src/main.rs` (`FYNDER_DATA`), docs/PACKAGING.md | Only the variable |
| Full-text content search, AI, clipboard history | Not | none | Out of scope |

## Known gaps
1. Pinyin matching.
2. Launcher dragging (position is read, never written).
3. Quick drive selection.
4. Portable option: only the `FYNDER_DATA` variable.
5. Aliases, folder bookmarks, offline markers in the launcher, Explorer-context ranking.
6. Explorer type-to-search, Quick Switch and Ctrl+G have no Windows run yet.
