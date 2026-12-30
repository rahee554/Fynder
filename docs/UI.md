<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Native Slint UI

Owner: SF-07/SF-08. Sources: `crates/app/ui`. Everything the Rust controller may use is exported by `ui/main.slint`; anything else is private. Doc comments in the `.slint` files are the detailed contract, this page is the overview.

## Character
A quiet Windows 11 tool: Segoe UI, cool neutral surfaces. Regions are told apart by tone and space, not by lines and boxes; only contrast themes draw the edges. Three things are its own:
- **The caret bar.** The selected row carries a short accent bar at its left edge, in every list, rail and size.
- **The line that works.** The hairline below the query field is also the indexing progress bar. When nothing is being indexed it is only a hairline.
- **Accent as ink.** The accent marks matched characters, the caret bar and the primary button. It is never a surface. Only one caret bar is visible at a time: it moves from the list to the action panel.

Nothing speaks up without a reason: hints for Ctrl keys, in the rows and in the footer, appear only while Ctrl is held, in the first frame and without a delay (AltGr shows nothing), the footer otherwise has two hints, the status dot appears only for work in progress and problems, and the Explorer bar has a status strip only when there is something to say.

No animation at all and no shadow drawn by us; translucency only with the Liquid Glass theme. Shadow and outer rounding come from DWM. On Windows 10 set `square-border`.

## Renderer rules (Slint 1.19 software renderer)
- No rotation or scale transforms, no inset shadows. Rounded clips, paths, gradients and box shadows work.
- Images are resized without smoothing. Deliver icons in exactly the drawn size (see "Icons" below). SVGs are fine, they are rasterised at the target size.
- `StyledText` can not elide and takes every pointer press that hits it. A `TouchArea` for a row with highlighted text must be its **last** child.
- Elided `Text` leaves up to one glyph width free after the ellipsis.
- Globals exist once per window instance.

## Tokens (`Theme` global, `ui/theme.slint`)
Globals exist **once per window instance**: set `dark`, `high-contrast`, `accent`, `font-scale` and `contrast` on every window (`window.global::<Theme>()`), at creation and on `SystemChanged`. `examples/support/mod.rs::theme` shows the generic bound.

Accent tones are computed in OKLCH: hue and chroma come from the user's accent, lightness is fixed. So any accent, including yellow, black or white, keeps the ratios below.

| Token | Light | Dark | Use |
|---|---|---|---|
| `base` | #f1f3f6 | #14161a | footer, rail, action panel, preview |
| `surface` | #fcfcfd | #1b1e23 | window body, lists |
| `raised` | #ffffff | #25292f | text fields, prompt |
| `control` | #eceff3 | #30363f | buttons, segmented controls |
| `control-hover` | #e3e7ec | #3a414b | the same under the pointer |
| `hover` | #eef1f5 | #262a31 | pointer over a row |
| `selection` | oklch(.93 .036 h) | oklch(.36 .062 h) | selected row |
| `line` | #e1e5ea | #2e333b | line under the query field; edges in contrast themes |
| `outline` | #818a96 | #757f8c | borders of text fields and switches, scroll thumb |
| `text` | #1a1e24 | #eceef1 | |
| `text-dim` | #566070 | #a9b1bc | paths, hints |
| `text-accent` | oklch(.47 .165 h) | oklch(.80 .105 h) | matched characters |
| `fill` / `on-fill` | oklch(.53 .165 h) / white | oklch(.72 .13 h) / #10141a | caret bar, toggle, primary button |

Type (px, times `font-scale`): query 20, heading 20, title 14, body 13, caption 12, micro 11 (section headings, key hints in rows). Weights 400 and 600.
Spacing on a 4 px grid; radii 4 (control), 6 (row), 8 (panel).
Rows: launcher 44, Explorer bar 34, table 30, section heading 26. Query field 56, bar 44, footer 32.

### Contrast
Worst case over ten accents (six presets, plus #ffd400, #00ff66, #111111, #ffffff). `examples/render_ui.rs` computes this from the live tokens and fails below 4.5:1 for text or 3:1 for outlines and fills.

| Pair (worst background) | Light | Dark | Contrast theme | Minimum |
|---|---|---|---|---|
| text | 14.77 | 12.39 | 21.00 | 4.5 |
| text-dim | 5.61 | 6.65 | 21.00 | 4.5 |
| text-accent (matches) | 5.50 | 7.36 | 17.53 | 4.5 |
| warning | 5.59 | 7.81 | 17.53 | 4.5 |
| danger | 5.77 | 7.04 | 17.53 | 4.5 |
| selection-text on selection | 13.40 | 9.08 | 14.40 | 4.5 |
| selection-text-dim on selection | 5.94 | 5.99 | 14.40 | 4.5 |
| match on selection | 5.14 | 5.72 | bold and underlined, no colour | 4.5 |
| on-fill on fill | 4.85 | 7.01 | 14.40 | 4.5 |
| text, text-dim, danger on `control` tones | 13.47, 5.12, 5.26 | 8.87, 4.76, 5.04 | 21.00, 21.00, 17.53 | 4.5 |
| fill (caret bar, progress) | 4.36 | 5.54 | 14.40 | 3 |
| outline | 3.08 | 3.55 | 21.00 | 3 |
| success (dot) | 4.83 | 9.53 | 21.00 | 3 |

"Contrast theme" is measured with the mock system colours of the example; the real ones come from Windows.

## Windows
`LauncherWindow`, `ExplorerBar` and `DeepSearchWindow` have `prepare()` (reset and focus, call before showing), `set-query(text, select-all)` and `results-updated(select)` (call after replacing `rows`). Setting properties never fires a callback; callbacks only report what the user did.

| Window | Size | In | Two-way | Callbacks |
|---|---|---|---|---|
| `LauncherWindow` | 640 wide, sets its own height | `rows`, `max-rows`, `scope`, `places-open`, `goes-there`, `status`, `notice`, `actions`, `actions-title`, `preview`, `square-border` | `query`, `selected`, `actions-open`, `preview-open` | `query-changed`, `activate(index, mods)`, `selection-changed`, `actions-requested(index)`, `action-chosen(index, id)`, `preview-requested(index)`, `complete(index)`, `places`, `favorite(index)`, `move-row(index, delta)`, `scope-removed`, `open-settings`, `open-deep-search`, `dismissed` |
| `ExplorerBar` | 440 wide, height set by Rust | `rows`, `max-rows`, `folder`, `places-open`, `status`, `notice`, `actions`, `actions-title`, `enter-selects`, `square-border` | `query`, `selected`, `actions-open` | as the launcher, plus `wanted-height-changed(height)`; no preview, scope or settings |
| `DeepSearchWindow` | 960x620, resizable, framed | `rows`, `scope`, `filters`, `active-filter`, `date-filter`, `sort-column`, `sort-descending`, `summary`, `selection-summary`, `status`, `notice`, `preview`, `prompt`, `prompt-error`; out `prompt-open`, `date-open` | `query`, `preview-open`, `current`, `list-active`, four column widths | `query-changed`, `filter-chosen`, `date-chosen(index)`, `sort-by(column)`, `select(index, ctrl, shift)`, `select-all`, `activate`, `context-menu(index, x, y)`, `command(id)`, `preview-requested`, `scope-removed`, `save-search`, `open-settings`, `prompt-accepted(text)`, `prompt-cancelled`, `dismissed` |
| `SettingsWindow` | 820x600, resizable, framed | `volumes`, `extra-folders`, `exclusions`, `excluded-programs`, `hotkeys`, `keywords`, `status`, `accents`, `windows-accent`, `turbo-available`, `version`, `data-folder`, `message` | `settings`, `page` | `changed` (read `settings`), `volume-*`, `turbo-scan`, `folder-*`, `exclusion-*`, `program-*`, `hotkey-captured(index, key, mods)`, `hotkey-cleared`, `keyword-*`, `clear-history`, `export-settings`, `import-settings`, `open-*` (`open-changelog`, `open-studio`, `open-website`, `open-licenses`, `open-data-folder`), `about-opened`, `dismissed` |
| `WidgetWindow` | 240x40 | `hint`, `square-border` | | `started(text)`, `open-launcher`, `dismissed` |

### What the controller has to know
1. **Rows.** Headings are not rows. The first row of a section carries `section`; every row carries `sections-above`, the number of headings at or above it, and `group`, the heading for screen readers. After a small change to the same list call `results-renewed` instead of `results-updated`: the list stays scrolled. Index N is therefore always result N.
2. **Names.** `title` is a `StyledText` built by `highlight(name, hits, colour)`: `Some(text-accent)`, or `None` in a contrast theme (bold and underlined instead); `name` is the plain text for screen readers. The match colour is baked in, so rebuild visible rows when the theme changes.
3. **Paths.** Split before the last component: `path-head` = `C:\Users\me`, `path-tail` = `\Documents`. The head is elided, the parent folder stays readable. No measuring in Rust.
4. **Icons** in exactly the drawn size: 32 px (launcher) or 16 px (Explorer bar, deep search), times scale factor and `font-scale`. They may arrive later: leave `icon` empty and a drawn glyph for `kind` shows, then `set_row_data` that row.
5. **Enter always reports.** Enter fires `activate(selected, mods)` even when `rows` is empty (index 0). If a query is still running, hold the Enter and run it when its results are set; if there are none, ignore it. Clicks and Ctrl+1..9 only report rows that exist.
6. **Explorer bar height.** Handle `wanted-height-changed` with one `SetWindowPos` that keeps the bottom edge. The layout hangs from the bottom, so the bar does not move.
7. **Deep search model.** Implement `Model` with lazy `row_data`; only visible rows are read. Selection lives in Rust (`selected` per row, anchor included). f32 row arithmetic is exact to 16.7 million rows.
8. **Actions on demand.** `show-actions()` (launcher, Explorer bar) opens the panel with the current `actions`, first one selected, without `actions-requested`. `actions-title` replaces the name of the selected row as heading, for example for a confirmation; reset it to empty afterwards.
9. **Prompts (deep search).** Set `prompt` (`title`, `detail`, `confirm`, `danger`, `input`), then `open-prompt(text, select-end)`. `select-end` is a **byte** offset into `text`: select the name without its extension with `name.rfind('.')`. `prompt-accepted(text)` leaves the prompt open: answer with `close-prompt()` or set `prompt-error`. Esc and Cancel close it and fire `prompt-cancelled`. A `danger` prompt starts on Cancel. The rest of the window takes no input meanwhile.
10. **Closing on focus loss** is up to Rust (`close-on-blur`); Slint has no signal for it here.

### Explorer bar content
An empty `folder` (This PC, home page) means all drives: the placeholder is "Search all drives", otherwise "Search in <folder>". Sections are "This folder", "This drive", "Other drives"; the blank launcher has "Favorites", "Recent files", "Recent folders", "Apps". `wanted-height` includes the headings, so `max-rows` rows are visible under any number of them.

`enter-selects` of the bar has no visible effect any more, because the bar shows no key hints.

### Modified (deep search)
A compact choice in the query row, left of the three buttons: **Any time**, **Last 24 hours**, **Last 7 days**, **Last 30 days**, **Last year** (365 days). It is quiet while it says "Any time" and takes the selection colour once a time is chosen. It is not in the row of the kind chips, which has no room left in the smallest window.

- It holds together with the text, the scope and the kind chip, through `Query.filters.modified`. A date typed in the field (`modified:`) wins.
- Without text there is no best match, so the newest come first and the "Modified" header says so. A header click picks another order as usual.
- Ctrl+M opens the list, Up and Down move, Enter or Space chooses, Esc or Ctrl+M closes. Any other key closes it and acts as usual. A press beside the list only closes it. The focus stays in the text field.
- A newly opened search starts with "Any time". A saved search does not contain the choice.

### Selection, copy, move, tags and dragging
- **Where:** every list of files. The first four points are about deep search; the small windows follow below.
- **A box in every row and one above the names.** A press on it toggles the row and leaves the others; a press elsewhere in the row selects only that row, as in Explorer. The box above selects all, or nothing when all are selected; a line in it means some.
- **The footer** shows "Copy to…", "Move to…", "Tags…" and a cross as soon as something is selected, with their keys. Without a selection the keys act on the current row.
- **Copy to and Move to** open a list of the last six folders and "Choose a folder…", or the dialog at once when no folder is known. A folder from the list asks once more, because one wrong key could send files there. Windows shows the progress and the conflicts.
- **Tags** are edited as text with commas. Several items show the tags they have in common; taking one away takes it from all.
- **The boxes are there only when needed** (owner, SF-40): once something is selected, or always with `appearance.always_checkboxes`. In deep search a single row that is only the current one does not bring them.
- **Launcher and Explorer bar** have a box on files and folders, not on drives, apps or commands, and none in file dialogs, which take one name. The ticked rows carry the selection colour; the row with the cursor then only has its bar. The footer (bar: the input row) says how many are selected. Enter opens all, and asks above ten. Esc takes the ticks away first; another text clears them, so nothing out of sight is ever copied or deleted.
- **Dragging** starts six pixels from the press and takes the row, or all ticked rows if it is one of them. The small windows hide once the mouse has left them, so that the target is visible, and close after a drop elsewhere.
- **The "Tag" choice** left of "Modified" appears once something has a tag. Its list and those of the footer behave like the list of "Modified".

### Basket, renaming many, undo and export (deep search)
- **Basket:** the choice "Basket" appears left of "Tag" once something is in it, with the number. It is a switch without a list: on, the table shows only the basket, and the text, the filters and the date still narrow it. Alt+B adds the selection, or takes it out when all of it is inside; the button in the footer then says "Take out". Esc leaves the basket before it closes the window.
- **Renaming many** (`components/rename-many.slint`): F2 with more than one selected. One panel with the way ("Replace text", "Number", "Letter case"), its fields, the list of old and new names and one line that says how many change or what is wrong. "Rename" is off until every name is good. Tab goes way, fields, buttons, and selects the text of a field; Enter renames from everywhere but "Cancel"; the arrows and Page keys scroll the list.
- **Undo:** Ctrl+Z when the list has the keyboard; while typing it belongs to the text. The question names what happens and where.
- **Export:** the first of the four buttons, or Alt+E, opens a list with three choices. What was saved or copied is said at the place of "n results".
- **Window:** place, size, columns, preview and "maximized" are kept in `deep-search-window.txt`. If the middle of the title bar would not be on a screen, the window opens in the middle of the one with the pointer.

### Action menu, keys while Ctrl is held, hidden items (SF-40)
- **Action menu** (`ActionPanel`): a rounded card (8 px) with 26 px rows inside the window. It never makes the window larger; what does not fit scrolls. It lists the main actions and "More…"; `appearance.full_actions` lists all.
- **Ctrl held:** the footer (bar: the input row) shows C Copy, X Cut, Space Select, H Hidden, F Full window. Releasing Ctrl brings back what was there. Ctrl+C and Ctrl+X belong to the text while some of it is marked.
- **Explorer bar:** the icons for the full window and for the settings are at the right end of the input row.
- **Hidden items:** a small eye (`HiddenButton`, no words; owner) is there only when a hidden item matches: in the footer of the launcher, in the input row of the bar, beside the number of results in deep search. It is crossed out while they are left out, and plain on the selection colour while they are shown. A click does what Ctrl+H does. The state lasts until the window closes. With "Always show hidden and system files" on it never appears.
- **Bring files here** (folder action): deep search with a "Bring to NAME" choice in the query row, the name of the folder as text, and "Move to NAME" (Alt+M) as the main button. Esc or the choice ends it.

### Liquid Glass (SF-40)
A fourth theme, never the default. `windows-platform/src/input/glass.rs` takes the part of the screen behind the window just before it shows (the window is left out of the picture), makes it small, blurs it and tints it so that text keeps 4.5:1; `GlassSheet` draws it and `GlassRim` the light edge. The picture is a still one, only in memory, and is dropped when the window hides. It costs 20 to 50 ms at opening. Settings and deep search use the live backdrop of Windows instead (22H2 or newer, `input/frame.rs`, `app/src/framed.rs`), so no picture is taken for them. A contrast theme of Windows wins.

### Folder, tidying up, chart and baskets
- **Big windows:** deep search and settings draw their own caption with icon, name, minimize, maximize and close (`components/caption.slint`, 32 px high); Windows keeps moving, sizing and snap (WINDOWS.md).
- **This folder** (bar, or launcher over a folder; not file dialogs or This PC): arrow up on the first row puts the open folder above the results with the badge "This folder", or up to three actions that fit the typed words (`app/src/here.rs`). A hint beside the field names the best one. Arrow down or Esc brings the results back. Ctrl held and Shift twice opens its action menu; switch on the General page.
- **Tidy up** (Alt+O): duplicate files (also Alt+D and a button in the footer), empty files and folders together or one of them, large files, not changed for two years. Duplicates stay in their groups; Alt+A ticks all but one. The empty start page has buttons for duplicates and for empty files and folders.
- **Deleting in deep search:** Delete goes to the Recycle Bin after a question. While Shift is held, the button in the footer and the one in the question are red and say "Delete permanently"; Shift+Delete is the key. The footer becomes a bar with the number that is done and "Stop" (Esc), then the result with the most common reason for what stayed. It leaves after 10 seconds, or with the next selection if something stayed. The list holds still until then, so that rows do not go empty one after the other.
- **Look in** (Alt+L, the chip "In Everywhere" in front of the field, a button on the start page): Downloads, Desktop, Documents, favorite folders, drives, any folder. It is the scope of everything in the window; the chip of the folder takes its place.
- **Duplicates of a folder:** with a folder as scope its files are compared with those everywhere. Those outside go first in each group and are never ticked by Alt+A. Also "Find duplicates" in the actions of a folder.
- **What is in here** (Alt+I, and in the actions of a folder or drive): a pane with bars by file extension and by folder; a click narrows the search.
- **Bring to one folder** (Alt+F): the "Bring files here" mode, started from a search.
- **Baskets:** the one without a name plus up to 20 named ones; Ctrl+Shift+B or the arrow beside "Basket" lists them.
- **Missing file:** the empty list explains why a typed path is not found, with a button.
- **Counts** on the filter buttons. **Hidden rows** are paler with a small crossed-out eye.
- **Action menu:** Settings > Appearance chooses and orders its entries. **Dragging:** As Windows, Copy or Move, on the same page.

### Update message
A small window in the bottom right corner of the screen with the mouse (`update-message.slint`), always on top, never activated, not in the taskbar. It stays until a button is pressed. When it is shown is in [UPDATE.md](UPDATE.md).

### About page
From top to bottom: identity (mark, name, version, one line), the buttons "Website", "What's new" (the changelog page) and "Licenses", the section "Updates", the section "On this PC", the section "Credits".

"On this PC" is four plain rows without charts: files and folders that can be searched, size of the index on disk, memory in use now (private working set) and a typical search time (the median of five searches for everyday words). They are measured on a worker thread when the page opens, without a timer, and are neither stored nor sent. A value that can not be had reads "not measured": an empty index, or a Windows before 10 22H2 for the memory.

Credits has two rows: "Powered by" with the link **Artflow Studio** (https://artflow.pk; accent ink, underlined, hand cursor, a tab stop with the focus ring, role button because Slint has no link role) and "Made with Slint" with the `AboutSlint` widget. All addresses are constants in `settings_ui.rs`.

The royalty-free licence of Slint (2.0, section 2) asks to show the `AboutSlint` widget on an "About" screen reachable from the top level menu, or else the badge on a public web page. The widget is therefore used as it is: it brings its own light or dark logo, version line and click to slint.dev. It only gets a width; a fixed height would clip it.

### Places and favorites
Ctrl+B in the launcher or the Explorer bar replaces the results by **Places**: "Favorites" (folders), "Drives" and "Recent folders". It is a mode of the same window (`app/src/places.rs`), not a window of its own. The launcher shows it as the scope "Places", the bar as "Search in Places". Ctrl+B again, or Backspace in the empty launcher field, brings back the search with its text. In the launcher the bookmark button in the footer does the same.

- **Typing** filters by name, then by path. The order does not change with use. One letter that is a drive (`d` or `d:`) puts that drive on top, so `Ctrl+B`, `d`, `Enter` goes to D:.
- **Enter** goes there: the Explorer window or the file dialog below follows. From the launcher too, because in a dialog the keyboard is often in the name field, where the bar does not start. Without such a window the folder opens in Explorer.
- **Tab** limits the search to the folder or drive. What is opened from there still goes to the window below.
- **Drives** show label, letter and free space. A drive that does not answer within 0.1 seconds is listed without it, and the row is completed later. A drive always has the drawn drive glyph, because its Windows icon would be the one of a folder. Drives have no "Rename", "Recycle Bin" or favorite.
- **Ctrl+D** adds the selected file, folder or app to the favorites or removes it, in every list. Favorites carry a star, except below the heading "Favorites". The row "Add … to favorites" at the end of that section takes the folder that Explorer shows; Enter is enough.
- **Alt+Up, Alt+Down** move a favorite, in Places and in the blank launcher, while no text is typed; "Move up" and "Move down" in the actions do the same. New favorites come last.

## Keyboard
Focus stays in the text field. Keys go through its `key-pressed`, so typing, IME and the text cursor keep working.

| Key | Launcher and Explorer bar | Deep search |
|---|---|---|
| Up, Down, Ctrl+P, Ctrl+N | move, wraps; Shift extends, Ctrl with an arrow keeps the ticks | move, no wrap; Shift extends, Ctrl with an arrow keeps the selection |
| Ctrl+Space | tick or untick the row | tick or untick the row |
| Alt+C, Alt+M | copy to, move to a folder | copy to, move to a folder |
| Alt+T | tags of the selection | the same |
| Alt+G | | list of tags |
| Alt+B | | into the basket or out of it |
| Alt+E | | export |
| Arrow up on the first row | the folder you are in | |
| Ctrl held, Shift twice | menu of the open folder (also from Explorer) | |
| Alt+O, Alt+D, Alt+A | | tidy up, find duplicates, tick all but one |
| Alt+I | | what is in here |
| Alt+F | | bring to one folder |
| Ctrl+Shift+B | | list of baskets |
| F5 | | read the folder again |
| Ctrl+click, Shift+click | tick, tick up to there | the same |
| PgUp, PgDn | one page | one page |
| Enter, Ctrl+Enter, Shift+Enter | `activate` with modifiers | the same, for the whole selection |
| Ctrl+1..9 | activate that row | choose that filter |
| Right (at the end of the text), Ctrl+O | action menu | Ctrl+O or Menu: native context menu |
| Ctrl held | shows `Ctrl+1..9` in the rows and the keys for the row in the footer or the bar | |
| Ctrl+H | with or without hidden items | the same |
| Tab | `complete` | |
| Ctrl+B | places, or back to the search | only the basket, or everything |
| Ctrl+D | favorite on or off | |
| Alt+Up, Alt+Down | move a favorite | |
| Alt+P | preview (launcher only) | preview pane |
| Ctrl+M | | "Modified" list |
| Ctrl+A, C, X, Z, Delete, Home, End | edit the text; Ctrl+A ticks all once something is ticked; Ctrl+C and Ctrl+X take the file when no text is marked | the list after an arrow key or click, the text after typing |
| Ctrl+Shift+C, F2, Ctrl+S | copy path, rename | copy path, rename one or many, save search |
| Ctrl+F, Ctrl+, | deep search, settings | settings |
| Backspace in an empty field | remove the scope; bar: close | remove the scope |
| Esc | menu, name or tags being typed, ticks, preview, query, then close. Bar: menu, ticks, then close | preview, query, basket, close |

In the Explorer bar Esc closes at once, because the user typed into a file list and expects to be back there.

## Accessibility
Lists, rows, tabs, switches and radio groups carry roles, labels and selected state. Focus never leaves the text field, so the selected row is announced through a polite live region (`name, folder, 3 of 8`). Settings controls are all tab stops with a 2 px focus ring. Contrast themes: pass the system colours in `Theme.contrast`.

Not verified yet: a real screen reader (Narrator, NVDA), IME composition, and touch. These need a live desktop.

## Examples
- `render_ui <folder>`: all states offscreen to PNG, keyboard checks, contrast table, frame times. Opens no window.
- `demo_ui`: the real windows with mock data, to click through.
- `support/mod.rs`: `highlight`, `split_path`, `sectioned` and a lazy table model, ready to be copied into the controller.

## Decisions
- **`StyledText` for matches, not text segments.** One shaping run keeps kerning, joined Arabic letters and right-to-left order intact, and it is one item per name. It can not elide, so overlong names fade out.
- **Own row recycling, not `ListView`.** A constant set of row elements is re-pointed at the visible slice. Typing and scrolling create no elements.
- **Results in the Explorer bar read top to bottom**, best match first, although the list grows upwards: Down means "next" in every window.
- **Selected row index lives in Slint**, the selection of the deep search table in Rust, because it can span rows that no element exists for.

## Screenshots
Mock data, rendered offscreen by `render_ui`; `@2` is scale factor 2. Shadow and outer rounding are missing because DWM draws them.

| | |
|---|---|
| Launcher | [light](screenshots/launcher-light@2.png), [dark](screenshots/launcher-dark@2.png), [suggestions](screenshots/launcher-suggestions-dark.png), [actions](screenshots/launcher-actions-dark.png), [Ctrl held](screenshots/launcher-ctrl-light.png), [preview](screenshots/launcher-preview-light.png), [calculator](screenshots/launcher-calculator.png), [indexing](screenshots/launcher-indexing.png), [long and international names](screenshots/launcher-international.png), [contrast theme](screenshots/launcher-contrast-theme.png), [places](screenshots/places-light@2.png) |
| Explorer bar | [light](screenshots/explorer-bar-light@2.png), [dark](screenshots/explorer-bar-dark@2.png), [places](screenshots/places-bar-dark@2.png) |
| Deep search | [light](screenshots/deep-search-preview-light@2.png), [dark](screenshots/deep-search-preview-dark@2.png), [rename](screenshots/deep-search-rename.png) |
| Settings, widget | [general](screenshots/settings-general-light.png), [indexing](screenshots/settings-indexing-light.png), [appearance](screenshots/settings-appearance-dark.png), [about](screenshots/settings-about-dark.png), [widget](screenshots/widget-light@2.png) |

## Frame times
Release build, software renderer into memory (no window, no copy to the screen), medians of 60. Lowest and highest of three runs on a machine that was compiling at the same time.

| | Scale 1.0 | Scale 2.0 |
|---|---|---|
| Launcher, full frame | 0.7 to 1.2 ms | 2.0 to 2.9 ms |
| Launcher, one row down | 1.0 to 1.8 ms | 2.3 to 3.2 ms |
| Launcher, 12 new rows | 1.7 to 3.0 ms | 2.8 to 3.5 ms |
| Deep search (1,000,000 rows), full frame | 1.8 to 3.5 ms | 4.8 to 7.3 ms |
| Deep search, page down | 3.8 to 8.3 ms | 6.3 to 9.9 ms |

`highlight()` takes 2 to 3 us per name.
