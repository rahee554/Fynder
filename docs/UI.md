# Native Slint UI

Owner: SF-07/SF-08. Sources: `crates/app/ui`. Everything the Rust controller may use is exported by `ui/main.slint`; anything else is private. Doc comments in the `.slint` files are the detailed contract, this page is the overview.

## Character
A quiet Windows 11 tool: Segoe UI, cool neutral surfaces, hairlines instead of cards. Three things are its own:
- **The caret bar.** The selected row carries a short accent bar at its left edge, in every list, rail and size.
- **The line that works.** The hairline below the query field is also the indexing progress bar. When nothing is being indexed it is only a hairline.
- **Accent as ink.** The accent marks matched characters, the caret bar and the primary button. It is never a surface.

No animation at all, no translucency, no shadow drawn by us. Shadow and outer rounding come from DWM. On Windows 10 set `square-border`.

## Renderer rules (Slint 1.19 software renderer)
@@RENDERER@@

## Tokens (`Theme` global, `ui/theme.slint`)
Globals exist **once per window instance**: set `dark`, `high-contrast`, `accent`, `font-scale` and `contrast` on every window (`window.global::<Theme>()`), at creation and on `SystemChanged`. `examples/support/mod.rs::theme` shows the generic bound.

Accent tones are computed in OKLCH: hue and chroma come from the user's accent, lightness is fixed. So any accent, including yellow, black or white, keeps the ratios below.

| Token | Light | Dark | Use |
|---|---|---|---|
| `base` | #f1f3f6 | #14161a | footer, rail, table header |
| `surface` | #fcfcfd | #1b1e23 | window body, lists |
| `raised` | #ffffff | #25292f | panels, controls |
| `hover` | #eef1f5 | #262a31 | pointer over a row |
| `selection` | oklch(.93 .036 h) | oklch(.36 .062 h) | selected row |
| `line` | #e1e5ea | #2e333b | hairlines, decorative |
| `outline` | #818a96 | #757f8c | control borders, scroll thumb |
| `text` | #1a1e24 | #eceef1 | |
| `text-dim` | #566070 | #a9b1bc | paths, hints |
| `text-accent` | oklch(.47 .165 h) | oklch(.80 .105 h) | matched characters |
| `fill` / `on-fill` | oklch(.53 .165 h) / white | oklch(.72 .13 h) / #10141a | caret bar, toggle, primary button |

Type (px, times `font-scale`): query 20, heading 20, title 14, body 13, caption 12, micro 11 (key hints only). Weights 400 and 600.
Spacing on a 4 px grid; radii 4 (control), 6 (row), 8 (panel).
Rows: launcher 44, Explorer bar 34, table 30, section heading 26. Query field 56, bar 44, footer 32.

### Contrast
Worst case over ten accents (six presets, plus #ffd400, #00ff66, #111111, #ffffff). `examples/render_ui.rs` computes this from the live tokens and fails below 4.5:1 for text or 3:1 for outlines and fills.

@@CONTRAST@@

## Windows
Every window has `prepare()` (reset and focus, call before showing), `set-query(text, select-all)` and `results-updated(select)` (call after replacing `rows`). Setting properties never fires a callback; callbacks only report what the user did.

| Window | Size | In | Two-way | Callbacks |
|---|---|---|---|---|
| `LauncherWindow` | 640 wide, sets its own height | `rows`, `max-rows`, `scope`, `status`, `notice`, `actions`, `preview`, `square-border` | `query`, `selected`, `actions-open`, `preview-open` | `query-changed`, `activate(index, mods)`, `selection-changed`, `actions-requested(index)`, `action-chosen(index, id)`, `preview-requested(index)`, `complete(index)`, `scope-removed`, `open-settings`, `open-deep-search`, `dismissed` |
| `ExplorerBar` | 440 wide, height set by Rust | `rows`, `max-rows`, `folder`, `status`, `notice`, `actions`, `square-border` | `query`, `selected`, `actions-open` | as the launcher, plus `wanted-height-changed(height)`; no preview, scope or settings |
| `DeepSearchWindow` | 960x620, resizable, framed | `rows`, `scope`, `filters`, `active-filter`, `sort-column`, `sort-descending`, `summary`, `selection-summary`, `status`, `notice`, `preview` | `query`, `preview-open`, `current`, `list-active`, four column widths | `query-changed`, `filter-chosen`, `sort-by(column)`, `select(index, ctrl, shift)`, `select-all`, `activate`, `context-menu(index, x, y)`, `command(id)`, `preview-requested`, `scope-removed`, `save-search`, `open-settings`, `dismissed` |
| `SettingsWindow` | 820x600, resizable, framed | `volumes`, `extra-folders`, `exclusions`, `excluded-programs`, `hotkeys`, `keywords`, `status`, `accents`, `windows-accent`, `turbo-available`, `version`, `data-folder`, `message` | `settings`, `page` | `changed` (read `settings`), `volume-*`, `turbo-scan`, `folder-*`, `exclusion-*`, `program-*`, `hotkey-captured(index, key, mods)`, `hotkey-cleared`, `keyword-*`, `clear-history`, `export-settings`, `import-settings`, `open-*`, `dismissed` |
| `WidgetWindow` | 240x40 | `hint`, `square-border` | | `started(text)`, `open-launcher`, `dismissed` |

### What the controller has to know
1. **Rows.** Headings are not rows. The first row of a section carries `section`; every row carries `sections-above`, the number of headings at or above it. Index N is therefore always result N.
2. **Names.** `title` is a `StyledText` built by `highlight(name, hits, theme.text-accent)`; `name` is the plain text for screen readers. The match colour is baked in, so rebuild visible rows when the theme changes.
3. **Paths.** Split before the last component: `path-head` = `C:\Users\me`, `path-tail` = `\Documents`. The head is elided, the parent folder stays readable. No measuring in Rust.
4. **Icons** may arrive later: leave `icon` empty and a drawn glyph for `kind` shows. Then `set_row_data` that row.
5. **Enter before the results are in.** `activate` reports a row of the model that is on screen. If a query is still running, hold the Enter until its results are set.
6. **Explorer bar height.** Handle `wanted-height-changed` with one `SetWindowPos` that keeps the bottom edge. The layout hangs from the bottom, so the bar does not move.
7. **Deep search model.** Implement `Model` with lazy `row_data`; only visible rows are read. Selection lives in Rust (`selected` per row, anchor included). f32 row arithmetic is exact to 16.7 million rows.
8. **Closing on focus loss** is up to Rust (`close-on-blur`); Slint has no signal for it here.

## Keyboard
Focus stays in the text field. Keys go through its `key-pressed`, so typing, IME and the text cursor keep working.

| Key | Launcher and Explorer bar | Deep search |
|---|---|---|
| Up, Down, Ctrl+P, Ctrl+N | move, wraps | move, no wrap; Shift extends |
| PgUp, PgDn | one page | one page |
| Enter, Ctrl+Enter, Shift+Enter | `activate` with modifiers | the same, for the whole selection |
| Ctrl+1..9 | activate that row | choose that filter |
| Right (at the end of the text), Ctrl+O | action menu | Ctrl+O or Menu: native context menu |
| Tab | `complete` | |
| Alt+P | preview (launcher only) | preview pane |
| Ctrl+A, C, X, Delete, Home, End | edit the text | the list after an arrow key or click, the text after typing |
| Ctrl+Shift+C, F2, Ctrl+S | | copy path, rename, save search |
| Ctrl+F, Ctrl+, | deep search, settings (launcher) | settings |
| Backspace in an empty field | remove the scope; bar: close | remove the scope |
| Esc | menu, preview, query, then close. Bar: menu, then close | preview, query, close |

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

## Frame times
@@TIMES@@
