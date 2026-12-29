<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Search specification

Grammar checked against `crates/search-core/src/parser.rs` at 96756b7. Items marked **Target** are design goals that the code does not yet meet or that were not checked.

## Grammar (as parsed)
- Words are separated by spaces. A word with a `-` in front is excluded (`-temp`). Exclusion works for plain words, quoted phrases, `ext:` and extension wildcards such as `*.pdf`. Other filters and scopes cannot be excluded; the parser adds a warning and ignores them.
- Quoted text is one phrase: `"my report"`. A quote with no closing mark takes the rest of the input.
- `*` and `?` in a name make a glob. `*.ext` becomes an extension filter.
- **Scope** is the first word only:
  - `E:` or `E:\`: drive E.
  - `E:repo`: drive E and the word `repo`. This is drive-scoped shorthand, not Windows drive-relative resolution.
  - `E:\Projects repo`: the folder and its subtree, then `repo`.
  - `"E:\My Projects" repo`: quoted path.
  - `\\server\share repo`: UNC share. A UNC path needs a server and a share.
  - `.` and `..` are resolved; `..` never goes above the root.
  - A scope that is not the first word gives a warning.
  - While a path is being typed, its last part is a normal word (`E:\Proj` scopes to `E:\` and searches for `Proj`).
- **Filters** (`key:value`):
  - Kinds: `folder:` (or `dir:`), `file:`, `doc:`, `pic:`, `video:`, `audio:`, and `ext:` with a list such as `ext:rs;toml`.
  - Other words for the kinds (`kinds::alias`): `image images img photo photos picture pictures pics` for `pic:`; `videos movie movies` for `video:`; `music song songs sound` for `audio:`; `document documents docs` for `doc:`; `folders files apps`. A custom filter with the same keyword goes first.
  - A filter with no words lists the newest files first. `.ts` is not a video (TypeScript); `.mts` is.
  - `tag:work`, `tag:"client a"`: items that the user gave this tag; several must all be there. Case does not matter. A tag with exactly that name wins, otherwise tags that begin with the text count. `tag:` alone means any tag. A custom filter named `tag` goes first.
  - Flags: `app:`, `recent:`, `fav:`, `hidden:`. They take no value. `hidden:` looks only among hidden items and inside hidden folders (a custom filter with that name goes first).
  - Custom filters: a keyword of the user's own that stands for a list of extensions, for example `src:` for `rs;toml`. See "Custom filters" below.
  - Unknown key: the whole word is searched as a literal name. Nothing widens the scope silently.
  - `size:` takes a bare size (`size:10mb`, about 10 % either way), a comparison (`>`, `<`), an exact value (`=10mb`), a range (`1mb..10mb`) and `empty`. Units: `b`, `kb`, `mb`, `gb`, `tb`. A bare number means megabytes. Reversed range ends are swapped.
  - `date:`, `modified:` and `dm:` take `today`, `yesterday`, `week`, `month`, `year`, a year (`2026`), a month (`2026-07`), a day (`2026-07-16`), a relative span (`7d`, `12h`, `2w`, `3m`, `1y`), comparisons, and ranges with `..`. Calendar periods use local time.
  - A value can be a quoted string glued to the key (`ext:"rs"`).
- Filter names are case insensitive.
- Input longer than 1024 characters is cut.

## Custom filters
- Added, changed and removed in Settings, Search, "Custom filters". They are saved in `search.custom_filters`, are part of export and import (an import replaces them), and apply to the next query in the launcher, the Explorer bar and deep search. Deep search also shows one chip for each.
- Keyword: up to 32 characters without spaces, colons or quotes, not starting with `-`. Refused: a keyword already in the list, a built-in filter word (`folder dir file doc pic video audio app recent fav ext size modified date dm`) and a single letter (`c:` is a drive). A colon typed after the keyword in the editor is dropped.
- Extensions: separated by `;`, `,` or spaces; `*.rs` and `.rs` mean `rs`. Up to 16 ASCII letters, digits, `.`, `_`, `-`, `+` each. At least one is needed.
- A settings file can also limit a filter to files or folders (`dirs`) or to folders on disk (`folders`). The editor shows this and keeps it, but can not set it; such a filter may have no extensions.
- Loading a settings file drops filters that break these rules.

## Explorer bar order (owner decision, docs/DECISIONS.md)
- In a folder or on a drive: "This folder", then "This drive", then "Other drives". Each section that has results gets at least two rows.
- On the desktop, in This PC and in Home: all drives are searched alike.
- A place typed into the query (`D: report`) wins over the place on screen.

## Visited folders and recent files (owner decision, docs/DECISIONS.md)
- The folder in the front Explorer window is remembered after it has been there about two seconds. Recent files from Windows are taken over. Only items in the index, on this PC, and only while history is on.
- A visit counts 0.3 of an open. Items directly inside a visited folder get up to 300 points.
- Usage adds at most what one match tier is worth, so a weak match never outranks a clearly better one. A pick for the same query counts more than frequency.
- Apps get 500 points over files, less than the gap between two match tiers.

## Matching
- Match tiers: exact name, prefix, word boundary, substring, fuzzy. The matcher is case folded and keeps the original text for display.
- Fuzzy matching runs only when fewer than 24 exact results are found (`FUZZY_BELOW` in `crates/index-engine/src/search.rs`) and only for terms of two or more characters.
- A quoted phrase is never fuzzy.
- A typed kind (`lms video:`, `lms *.pdf`, a custom filter) lets the words also be only in the names of folders above (`Filters::inside`, `above` in `index-engine/src/search.rs`). A name with the word ranks first. `ext:` and the filter buttons do not do this: they only narrow the list, so the number on a button or a chart bar is what a click shows. Without a kind filter at least one word must be in the name when there is only one (`lms` alone finds the folder, not all that is in it). `lms\ video:` keeps only what is below a folder that matches `lms`.
- When nothing is found and the text or the chosen folder is a path that exists, `nothing` (`app/src/search.rs`) says why (`Engine::missing`: drive not searched, first scan running, left out, name only, not read yet) and offers the Indexing settings or reading that folder again (`Engine::reread`, also F5 in deep search). Folders that can not be read then keep what the index has in them, and a drive that is away changes nothing.
- Negative terms exclude after the search.
- No regex.

- All words of the query in the name, in order and with only separators between them, count as one term: `rust projects` is an exact match for `Rust Projects` (`score_run`). A record that has one of its words only in a parent folder ranks below all records with every word in the name.
- Items directly in the searched folder get `NEAR_BONUS` (7000), so what the open Explorer window shows comes before items deeper down.
- Similar names: only if nothing matches, a second pass allows one wrong, missing, extra or swapped letter at the start of a word (words of 4 bytes or more), or names with only some of the words. They stand under "Similar names". Quoted phrases and exclusions stay strict.

## Hidden folders (owner decision, SF-36)
- Hidden folders and what is in them are in the index. Since SF-40 (owner) a search leaves out every hidden or system item and everything inside a hidden folder, and only says that something was left out (`SearchResults::has_hidden`). Ctrl+H runs the search again with them, until the window closes; their rows carry the badge "Hidden".
- `hidden:` asks for them directly. `recent:` and `fav:` show items wherever they are.
- A search inside a hidden folder (opened in Explorer, or chosen with Tab) is an ordinary search.
- Settings > Search > "Always show hidden and system files" lists everything as before.

## Fast while typing: the name map (SF-31)
- Per snapshot, in memory only, a Bloom filter of the three-byte pieces of each block of 1024 names (`NameMap` in `crates/index-engine/src/base.rs`), about 1 byte per item. A search reads only blocks that can hold all pieces of a word. It can name a block too many, never one too few; a test compares results with and without it.
- Built by a thread of its own after the snapshot is loaded or written. Until it is there, searches read all names, as before. The index files are unchanged, so nothing is indexed again for it.

## Results that come in parts (SF-31)
- After Tab into a drive or folder, the launcher searches there first and shows that; then it searches everything and adds the rest under "Everywhere else".
- The Explorer bar waits 40 ms for all sections together; if the other drives need longer, "This folder" is shown first. A selection the user made stays on its row.
- If the open folder is not in the index, its own entries are read directly from disk (fixed drives only, at most 5000 entries and 100 ms).

## Pinyin (SF-24, after 0.1.0)
- A plain word with a Latin letter also finds Chinese names by Pinyin (`crates/search-core/src/pinyin.rs`): full syllables (`beijing` finds 北京), first letters (`bj`), both mixed (`beij`, `bjing`), the last syllable possibly half typed. `ü` is typed `v` (`lue` also works for `lüe`). `zh`, `ch` and `sh` are not one first letter inside a word: use `z`, `c`, `s`.
- The match is one contiguous run of the name; other characters match as written (`bjrep` finds `北京report`). Up to 4 readings per character. Only U+4E00..U+9FFF.
- A Pinyin match scores 1000 below the direct match of the same kind (exact, prefix, word, substring), so the direct one wins.
- One query does not mix a Pinyin word with an abbreviation of a file name: `bj qrep` does not find `北京 quarterly report`, but `bj quarterly` does. Places (Ctrl+B) does not look for Pinyin.
- Quoted phrases, globs, path terms and excluded words stay literal. Parent folders match by Pinyin like names. Words over 63 bytes are literal.
- Cost: names without Chinese characters are never decoded. For plain words with a letter the engine first notes, once per snapshot and in memory only, which blocks of 4096 records hold such a character, and looks by Pinyin only there; the index format is unchanged.
- The table is built by `crates/search-core/build.rs` from the `pinyin` crate and its pinyin-data (MIT); only the table is linked.

## Query pipeline (current shape)
Parse, then scan the partitions that the scope selects, then score, then return the best hits. What an offline drive or share shows is not verified on Windows. An offline extra folder keeps its index, but is not searchable after a restart until it is back (SF-19 M5).

**Target, not met or not checked:**
- Snapshots and cancellation by generation ID (cancellation exists in the app's `Searcher`; not checked in depth).
- Hot cache for query prefixes, folder children and icons, with budgets of 8 MiB each. The SF-19 review found no query or folder-children cache at a5ae8e7; not re-checked since.
- Stable result IDs across renames.
- Requery when the index generation changes.

## Acceptance (targets)
- The engine tests (`crates/index-engine/src/tests.rs`) compare against a reference model. The parser tests cover sizes, dates, scopes and malformed input.
- Not yet tested: a query that touches only one partition (partitions touched are not instrumented), disconnected drives on Windows, ACL changes, junction loops on a real drive, and the hot cache.
