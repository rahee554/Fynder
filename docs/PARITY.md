<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Parity checklist

Checked against the code at 1c0d032. Baseline: the public Listary pages in docs/REFERENCES.md.

States: **Implemented** (code path exists; "live" if run on Windows as in docs/STATUS.md), **Partly** (named gap), **Not** (no code).

| Capability | State | Proof (crates/) | Gap or note |
|---|---|---|---|
| Activation by double Ctrl | Implemented | `windows-platform/src/input/state.rs`, `input/hook.rs` | Live test on GitHub |
| Configurable shortcuts | Implemented | `app/src/settings_ui/model.rs`, `launcher-core/src/settings.rs` | Settings window run live |
| Full-screen exclusion | Implemented | `app/src/app.rs` (`disable_in_fullscreen`) | Not run live |
| File and folder search (fuzzy, prefix, substring) | Implemented | `index-engine/src/search.rs`, `search-core/src/matcher.rs` | Live: typing and highlights |
| Scoped search (drive, folder, quoted path, UNC) | Implemented | `search-core/src/parser.rs` | Parser tests |
| Filters `ext:`, `doc:`, `pic:`, `video:`, `audio:`, `folder:`, `file:` | Implemented | `search-core/src/parser.rs`, `kinds.rs` | |
| `size:`, `date:` / `modified:` / `dm:` | Implemented | `search-core/src/parser.rs` | Parser tests |
| `recent:`, `fav:`, `app:` | Implemented | `search-core/src/parser.rs`, `app/src/search.rs` | |
| Custom filters | Implemented | `search-core/src/parser.rs` (`CustomFilter`), `app/src/settings_ui.rs` | Live test on GitHub. Editor in Settings > Search, not run live; folder and kind limits only in the settings file |
| Aliases | Implemented | `launcher-core/src/commands.rs` (`resolve_user`), settings page Commands & web | A custom command is a short name for a program, folder or file |
| Web keyword searches | Implemented | `launcher-core/src/web.rs` | |
| Calculator | Implemented | `launcher-core/src/calc.rs` | Live at a5ae8e7 |
| Installed apps | Implemented | `windows-platform/src/shell/apps.rs` | |
| Custom commands with explicit execution | Partly | `launcher-core/src/commands.rs`, `app/src/exec.rs` | Editor and confirmations not all run |
| Open, reveal, copy path | Implemented | `windows-platform/src/shell/actions.rs`, `app/src/deep/actions.rs` | Live test on GitHub: open and reveal from the launcher and the Explorer bar |
| Windows shell context menu | Implemented | `windows-platform/src/shell/context_menu.rs`, `app/src/deep/actions.rs` | Not run live |
| Recycle Bin delete with confirmation | Implemented | `windows-platform/src/shell/recycle_sink.rs`, `app/src/deep/actions.rs` | Cancel is the default; no permanent delete |
| Terminal in folder | Implemented | `app/src/exec.rs` | Not run live |
| Previews on demand | Implemented | `app/src/preview.rs`, `windows-platform/src/shell/preview.rs` | Live test on GitHub. Image codecs run in-process (SECURITY.md) |
| Action panel | Implemented | `app/src/overlay.rs`, `app/ui/components/controls.slint` | Live at a5ae8e7 |
| History | Implemented | `launcher-core/src/history.rs`, `app/src/core.rs` | Query history recorded, not read |
| Favorites | Implemented | `app/src/overlay.rs` (`toggle_favorite`), `search-core/src/usage.rs` | Ctrl+D: live test on GitHub; action panel not run live |
| Ranking | Implemented | `search-core/src/matcher.rs`, `usage.rs`, `index-engine/src/search.rs`, `app/src/search.rs` (`bar`) | In Explorer: this folder, this drive, other drives |
| Recommendations | Partly | blank launcher sections, `app/src/search.rs` | Favorites, recent files and folders, apps |
| Visited folders | Implemented | `app/src/core.rs` (`note_folder`, `record_visit`) | Not run live |
| Pinyin | Implemented | `search-core/src/pinyin.rs` | Full syllables, first letters and mixed; live test on GitHub |
| Unicode matching | Implemented | `search-core/src/text.rs` | |
| Indexed NTFS drives | Implemented | `windows-platform/src/ntfs/*`, `index-engine/src/engine.rs` | Walker timed; turbo scan not run elevated |
| Non-NTFS fallback walk | Implemented | `windows-platform/src/fs/walk.rs`, `fs/watch.rs` | |
| Removable drives | Partly | `windows-platform/src/fs/volumes.rs` | Not run |
| Network and UNC folders | Partly | `windows-platform/src/fs/volumes.rs`, `app/src/core.rs` | Offline folder not searchable after restart (SF-19 M5) |
| Extra folders | Partly | `app/src/settings_ui.rs`, `app/src/core.rs` | Folder picker not run live |
| Exclusions | Implemented | `index-engine/src/rules.rs`, `app/src/settings_ui/model.rs` | Settings run live |
| Offline markers | Implemented | `app/src/item.rs` (`Item::found`), `app/src/search.rs` | "Offline" badge in the launcher, the Explorer bar and deep search |
| Priority folders, pause, rebuild per drive | Partly | `index-engine/src/engine.rs`, `app/src/core.rs` | Not run live |
| Explorer type-to-search | Implemented | `windows-platform/src/input/hook.rs`, `input/state.rs`, `windows-platform/src/explorer/*` | Live test on GitHub: folder, This PC, desktop. Explorer tabs not run |
| Quick Switch to Open and Save dialogs | Implemented | `app/src/app.rs` (`quick_switch`), `windows-platform/src/explorer/dialogs.rs` | Live test on GitHub: new, old and save dialogs. Following without a key is off by default and not run |
| Ctrl+G | Implemented | `app/src/app.rs`, `explorer/dialogs.rs` | Live test on GitHub |
| Recent and favorite folders | Partly | `app/src/places.rs`, `launcher-core` history | Favorites: live test on GitHub (launcher, Explorer, open dialog); recent folders in Places not run live |
| Folder bookmarks | Implemented | `app/src/places.rs`, `search-core/src/usage.rs` | Ctrl+B; own order; live test on GitHub |
| Tray menu | Implemented | `windows-platform/src/input/tray.rs`, `input/service.rs` | Live test on GitHub |
| Start with Windows | Implemented | `windows-platform/src/input/window.rs` (`set_autostart`), installer | Installer test on GitHub: entry set, silent start in the tray, removed on uninstall |
| Single instance | Implemented | `windows-platform/src/input/instance.rs` | Live: second start shows launcher |
| Widget | Implemented | `app/src/widget.rs`, `app/ui/windows/widget.slint` | Off by default; not run live |
| Deep search window | Implemented | `app/src/deep.rs`, `app/src/deep/*`, `app/ui/windows/deep-search.slint` | Live test on GitHub: Ctrl+F, double Ctrl twice, typing |
| Multi-select | Implemented | `app/src/deep/selection.rs` | Not run live |
| Sortable columns | Implemented | `app/src/deep/model.rs`, `deep-search.slint` | Not run live |
| Saved searches | Implemented | `app/src/deep/actions.rs`, `app/src/deep/query.rs` | Save and remove; removal fixed in 18fa02d |
| Settings window | Implemented | `app/src/settings_ui.rs`, `app/ui/windows/settings.slint` | Live: nine pages |
| Settings import and export | Implemented | `app/src/settings_ui.rs`, `settings_ui/model.rs` | Not run live |
| Light, dark, accent, font scale | Implemented | `app/ui/theme.slint` | Renders reviewed (SF-07) |
| Launcher position (drag) | Implemented | `app/src/app.rs` (`launcher_moved`, `place_launcher`), `launcher.slint` | Not run live |
| Quick drive selection | Implemented | `app/src/places.rs` | Ctrl+B and a letter: live test on GitHub with C:; offline, locked and removable drives not run |
| Portable mode | Implemented | `app/src/main.rs` (`own_data_folder`), docs/PACKAGING.md | A folder `fynder-data` next to the program, or `FYNDER_DATA` |
| Automatic updates | Implemented | `app/src/update.rs`, `windows-platform/src/update.rs`, `installer/fynder.iss`, `scripts/test-update.ps1` | Live test on GitHub: per user, all users, portable, refused downloads; the administrator prompt is not covered |
| Full-text content search, AI, clipboard history | Not | none | Out of scope |

## Known gaps
1. The live test runs on Windows Server 2025. Explorer tabs of Windows 11 need a person at the keyboard.

## Ideas from the Listary 7 beta changelog
Read on 2026-12-26 (docs/REFERENCES.md has the Listary pages). Not built, in the order of their use:
- Tell why a file is not found: its drive is off, the folder is left out, closed or hidden.
- F5 in deep search reads the shown folder again.
- Deep search opens where it was closed, with its size and columns.
- Number of results per kind on the filter buttons.
- A notice when another program holds the hotkey.
- An Arm64 build.

Taken over in the unreleased version: actions with visible shortcuts, "Open in VS Code", a date filter in deep search.
