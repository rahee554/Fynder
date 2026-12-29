//! Typed user settings (docs/PRODUCT.md "Preferences", docs/SECURITY.md). Owner: SF-12.
//!
//! Every field has a default, so old and partial files load and unknown fields are ignored. A file
//! that is not a JSON object or does not fit the schema is moved aside (never overwritten). Values
//! are clamped and lists are de-duplicated by `validate`. Imports are size limited and arrive with
//! custom actions and user commands disabled, so an imported file can not add something runnable.

use crate::clean::{clean_text, dedupe_by, folded, is_absolute_path, valid_keyword, MAX_ITEMS};
use crate::commands::{self, CommandId, CommandScope};
use crate::persist::{self, LoadNote, Raw};
use crate::web::{self, WebKeyword};
use search_core::parser::CustomFilter;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// Version written by this build. Older documents are migrated on load.
pub const CURRENT_VERSION: u32 = 1;
/// Largest settings file that `load` reads and the largest accepted import.
pub const MAX_FILE_BYTES: u64 = 1 << 20;
pub const MIN_MAX_ROWS: u32 = 8;
pub const MAX_MAX_ROWS: u32 = 12;
pub const MIN_BAR_ROWS: u32 = 6;
pub const MAX_BAR_ROWS: u32 = 10;
const FORBIDDEN_NAME_CHARS: [char; 9] = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportError {
    TooLarge { max_bytes: u64 },
    Invalid(String),
}

/// A position as a fraction (0..=1) of the monitor's work area.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    fn clamped(self) -> Option<Point> {
        (self.x.is_finite() && self.y.is_finite())
            .then(|| Point { x: self.x.clamp(0.0, 1.0), y: self.y.clamp(0.0, 1.0) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Light,
    Dark,
    /// Liquid Glass, as light or dark as Windows.
    Glass,
    #[default]
    #[serde(other)]
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    #[default]
    #[serde(other)]
    Comfortable,
}
/// What dragging files from a list to a folder does, unless Ctrl or Shift is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dragging {
    Copy,
    Move,
    /// As in Explorer: moves on the same drive, copies to another.
    #[default]
    #[serde(other)]
    Windows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnterOnFile {
    Select,
    #[default]
    #[serde(other)]
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionScope {
    Files,
    Folders,
    #[default]
    #[serde(other)]
    Any,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub general: General,
    pub hotkeys: Hotkeys,
    pub explorer: Explorer,
    pub index: Index,
    pub search: Search,
    pub web: Vec<WebKeyword>,
    pub commands: Commands,
    pub actions: Vec<CustomAction>,
    pub appearance: Appearance,
    pub privacy: Privacy,
    pub widget: Widget,
    pub updates: Updates,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    /// BCP 47 style tag such as `en` or `pt-BR`.
    pub language: String,
    pub start_with_windows: bool,
    pub show_tray: bool,
    /// `None` centres the launcher on the active monitor.
    pub launcher_position: Option<Point>,
    pub max_rows: u32,
    /// Hide the launcher when another window is clicked.
    pub close_on_blur: bool,
    pub dragging: Dragging,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub double_ctrl: bool,
    /// Double Ctrl while the launcher is open moves the search to the deep search window.
    pub double_ctrl_again_deep: bool,
    /// Ctrl held and Shift tapped twice: the actions of the folder that is open in Explorer.
    pub folder_menu: bool,
    /// Chords such as `Ctrl+G`; empty means unbound. Empty by default: `Alt+Space` is the system menu.
    pub launcher: String,
    pub deep_search: String,
    pub quick_switch: String,
    /// Opens the launcher limited to the folder shown in Explorer.
    pub search_folder: String,
    /// Executable names where hotkeys stay silent, such as `game.exe`.
    pub excluded_apps: Vec<String>,
    pub disable_in_fullscreen: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Explorer {
    pub type_to_search: bool,
    pub desktop: bool,
    pub dialogs: bool,
    pub enter_on_file: EnterOnFile,
    pub auto_quick_switch: bool,
    /// Rows in the corner popup.
    pub max_rows: u32,
    pub excluded_apps: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Index {
    pub volumes: Vec<VolumeSetting>,
    pub extra_folders: Vec<String>,
    /// The drive that holds Windows, used when `volumes` has no entry for it. Off by default
    /// (docs/DECISIONS.md, 2026-12-26): its files are found only through the Downloads folder.
    pub system_drive: bool,
    /// Personal folders (Downloads, Desktop, ...) are indexed on their own, also when their drive is not.
    pub personal_folders: PersonalFolders,
    /// Folders the user stays in and that are not indexed yet are indexed in the background.
    pub visited_folders: bool,
    /// Folders full of generated or run-time files are found by their name only, see
    /// `index_engine::smart`.
    pub smart_folders: bool,
    /// The folders from `visited_folders`, newest visit first. This is history: never exported.
    pub visited: Vec<VisitedFolder>,
    pub network_allowed: bool,
    pub removable_allowed: bool,
    pub exclusions: Exclusions,
    pub priority_folders: Vec<String>,
}

/// Per volume switches, keyed by the volume key of `index_engine::provider::VolumeInfo`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumeSetting {
    pub key: u64,
    pub enabled: bool,
    pub paused: bool,
}

/// Mirrors `index_engine::provider::Exclusions`: absolute paths and folder names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Exclusions {
    pub paths: Vec<String>,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Search {
    pub custom_filters: Vec<CustomFilter>,
    pub fuzzy: bool,
    pub show_hidden: bool,
    /// Installed applications are part of the results.
    pub apps: bool,
    pub calculator: bool,
    /// Favorites, recent items and apps before anything is typed.
    pub suggestions: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Commands {
    /// Names from `commands::CommandId::as_str`. Unknown names are dropped on validation.
    pub disabled_builtins: Vec<String>,
    pub user: Vec<UserCommand>,
}

/// A user command with a template. Data only: running it is the caller's job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserCommand {
    pub keyword: String,
    pub title: String,
    /// Template such as `code {path}`. Passed as typed arguments, never through a shell.
    pub template: String,
    pub scope: CommandScope,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomAction {
    pub title: String,
    pub program: String,
    pub args: String,
    pub scope: ActionScope,
    pub hotkey: String,
    pub keyword: String,
    pub admin: bool,
    pub hidden: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: Theme,
    pub accent: Option<Rgb>,
    pub font_scale: f32,
    pub density: Density,
    /// Boxes in front of files before anything is selected.
    pub always_checkboxes: bool,
    /// The menu of a result has every action, not the main ones and "More…".
    pub full_actions: bool,
    /// Ids of the actions in the short menu, in their order. Empty: the usual ones.
    pub menu: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Privacy {
    /// When false nothing is recorded, existing history is cleared and personalization stops.
    pub history_enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Updates {
    /// Look for a new version once a day and install it (docs/UPDATE.md).
    pub automatic: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Widget {
    pub enabled: bool,
    pub position: Option<Point>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: CURRENT_VERSION,
            general: General::default(),
            hotkeys: Hotkeys::default(),
            explorer: Explorer::default(),
            index: Index::default(),
            search: Search::default(),
            web: web::default_keywords(),
            commands: Commands::default(),
            actions: Vec::new(),
            appearance: Appearance::default(),
            privacy: Privacy::default(),
            widget: Widget::default(),
            updates: Updates::default(),
        }
    }
}

impl Default for General {
    fn default() -> Self {
        General {
            language: "en".into(),
            start_with_windows: false,
            show_tray: true,
            launcher_position: None,
            max_rows: 10,
            close_on_blur: true,
            dragging: Dragging::default(),
        }
    }
}

impl Default for Hotkeys {
    fn default() -> Self {
        Hotkeys {
            double_ctrl: true,
            double_ctrl_again_deep: true,
            folder_menu: true,
            launcher: String::new(),
            deep_search: String::new(),
            quick_switch: "Ctrl+G".into(),
            search_folder: String::new(),
            excluded_apps: Vec::new(),
            disable_in_fullscreen: true,
        }
    }
}

impl Default for Explorer {
    fn default() -> Self {
        Explorer {
            type_to_search: true,
            desktop: true,
            dialogs: true,
            enter_on_file: EnterOnFile::Open,
            auto_quick_switch: false,
            max_rows: 8,
            excluded_apps: Vec::new(),
        }
    }
}

impl Default for VolumeSetting {
    fn default() -> Self {
        VolumeSetting { key: 0, enabled: true, paused: false }
    }
}

/// The personal folders of the user, each known to Windows by its id (so that a moved folder is
/// found where it is). All on by default; the rest of the system drive stays off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersonalFolders {
    pub downloads: bool,
    pub desktop: bool,
    pub documents: bool,
    pub pictures: bool,
    pub music: bool,
    pub videos: bool,
}

impl Default for PersonalFolders {
    fn default() -> Self {
        PersonalFolders {
            downloads: true,
            desktop: true,
            documents: true,
            pictures: true,
            music: true,
            videos: true,
        }
    }
}

impl PersonalFolders {
    /// At least one personal folder is ticked.
    pub fn any(&self) -> bool {
        self.downloads || self.desktop || self.documents || self.pictures || self.music || self.videos
    }
}

/// A folder the user stayed in, and when that was last.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisitedFolder {
    pub path: String,
    /// Unix seconds.
    pub last_visit: i64,
}

impl Default for Index {
    /// Also what an old file without these fields gets (`serde(default)` uses this impl).
    fn default() -> Self {
        Index {
            volumes: Vec::new(),
            extra_folders: Vec::new(),
            system_drive: false,
            personal_folders: PersonalFolders::default(),
            visited_folders: true,
            smart_folders: true,
            visited: Vec::new(),
            network_allowed: false,
            removable_allowed: false,
            exclusions: Exclusions::default(),
            priority_folders: Vec::new(),
        }
    }
}

impl Default for Exclusions {
    fn default() -> Self {
        Exclusions {
            paths: Vec::new(),
            names: vec!["$Recycle.Bin".into(), "System Volume Information".into()],
        }
    }
}

impl Default for Search {
    fn default() -> Self {
        Search {
            custom_filters: Vec::new(),
            fuzzy: true,
            show_hidden: false,
            apps: true,
            calculator: true,
            suggestions: true,
        }
    }
}

impl Default for UserCommand {
    fn default() -> Self {
        UserCommand {
            keyword: String::new(),
            title: String::new(),
            template: String::new(),
            scope: CommandScope::Any,
            enabled: true,
        }
    }
}

impl Default for CustomAction {
    fn default() -> Self {
        CustomAction {
            title: String::new(),
            program: String::new(),
            args: String::new(),
            scope: ActionScope::Any,
            hotkey: String::new(),
            keyword: String::new(),
            admin: false,
            hidden: false,
            enabled: true,
        }
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance {
            theme: Theme::System,
            accent: None,
            font_scale: 1.0,
            density: Density::Comfortable,
            always_checkboxes: false,
            full_actions: false,
            menu: Vec::new(),
        }
    }
}

impl Default for Privacy {
    fn default() -> Self {
        Privacy { history_enabled: true }
    }
}

impl Default for Updates {
    fn default() -> Self {
        Updates { automatic: true }
    }
}

impl Settings {
    /// Reads `path`. Missing: defaults. Unusable: the file is moved to `settings.corrupt-<n>.json`
    /// and defaults are returned. The note says which happened.
    pub fn load(path: &Path) -> (Settings, LoadNote) {
        match persist::read_object(path, MAX_FILE_BYTES) {
            Raw::Missing => (Settings::default(), LoadNote::Missing),
            Raw::Unreadable(reason) => (Settings::default(), LoadNote::Unreadable { reason }),
            Raw::Invalid(reason) => (Settings::default(), persist::corrupt(path, reason)),
            Raw::Value(map) => match Settings::from_map(map) {
                Ok((mut settings, from_version, migrated)) => {
                    settings.validate();
                    (settings, LoadNote::Loaded { from_version, migrated })
                }
                Err(reason) => (Settings::default(), persist::corrupt(path, reason)),
            },
        }
    }

    /// Validates a copy and writes it atomically.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut copy = self.clone();
        copy.validate();
        persist::save_json(path, &copy)
    }

    /// The document as pretty JSON, for export.
    pub fn export_bytes(&self) -> io::Result<Vec<u8>> {
        let mut copy = self.clone();
        copy.validate();
        // Folders the user visited are history, like the history file: they stay on this PC.
        copy.index.visited.clear();
        serde_json::to_vec_pretty(&copy).map_err(io::Error::other)
    }

    /// Imports a document. Size limited, validated, and custom actions and user commands arrive
    /// disabled.
    pub fn import_bytes(bytes: &[u8]) -> Result<Settings, ImportError> {
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(ImportError::TooLarge { max_bytes: MAX_FILE_BYTES });
        }
        let map = persist::parse_object(bytes).map_err(ImportError::Invalid)?;
        let (mut settings, _, _) = Settings::from_map(map).map_err(ImportError::Invalid)?;
        settings.validate();
        for action in &mut settings.actions {
            action.enabled = false;
        }
        for command in &mut settings.commands.user {
            command.enabled = false;
        }
        Ok(settings)
    }

    /// Reads and imports a file, refusing to read more than the import limit.
    pub fn import_file(path: &Path) -> Result<Settings, ImportError> {
        let file = File::open(path).map_err(|e| ImportError::Invalid(e.to_string()))?;
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| ImportError::Invalid(e.to_string()))?;
        Settings::import_bytes(&bytes)
    }

    /// Built-in commands the user turned off, as ids.
    pub fn disabled_commands(&self) -> Vec<CommandId> {
        self.commands.disabled_builtins.iter().filter_map(|n| CommandId::from_name(n)).collect()
    }

    fn from_map(mut map: Map<String, Value>) -> Result<(Settings, u32, bool), String> {
        let from =
            map.get("version").and_then(Value::as_u64).map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX));
        let migrated = migrate(&mut map, from);
        let settings: Settings = serde_json::from_value(Value::Object(map))
            .map_err(|e| format!("settings do not match the schema: {e}"))?;
        Ok((settings, from, migrated))
    }

    /// Clamps ranges, cleans text, drops invalid or duplicate entries and caps list lengths.
    pub fn validate(&mut self) {
        self.version = CURRENT_VERSION;

        let g = &mut self.general;
        g.language = clean_language(&g.language);
        g.max_rows = g.max_rows.clamp(MIN_MAX_ROWS, MAX_MAX_ROWS);
        g.launcher_position = g.launcher_position.and_then(Point::clamped);

        let h = &mut self.hotkeys;
        chord(&mut h.launcher, "");
        chord(&mut h.deep_search, "");
        chord(&mut h.quick_switch, "Ctrl+G");
        chord(&mut h.search_folder, "");
        sanitize_names(&mut h.excluded_apps);

        self.explorer.max_rows = self.explorer.max_rows.clamp(MIN_BAR_ROWS, MAX_BAR_ROWS);
        sanitize_names(&mut self.explorer.excluded_apps);

        let index = &mut self.index;
        sanitize_paths(&mut index.extra_folders);
        sanitize_paths(&mut index.exclusions.paths);
        sanitize_names(&mut index.exclusions.names);
        sanitize_paths(&mut index.priority_folders);
        dedupe_by(&mut index.volumes, |v| v.key.to_string());
        index.volumes.truncate(MAX_ITEMS);

        if self.privacy.history_enabled {
            crate::visited::sanitize(&mut self.index.visited);
        } else {
            self.index.visited.clear();
        }

        sanitize_filters(&mut self.search.custom_filters);

        self.web.retain_mut(WebKeyword::sanitize);
        dedupe_by(&mut self.web, |k| folded(&k.keyword));
        self.web.truncate(MAX_ITEMS);

        self.commands.sanitize();

        self.actions.retain_mut(CustomAction::sanitize);
        let mut seen = HashSet::new();
        self.actions.retain(|a| a.keyword.is_empty() || seen.insert(folded(&a.keyword)));
        self.actions.truncate(MAX_ITEMS);

        let a = &mut self.appearance;
        a.menu.truncate(MAX_ITEMS);
        a.font_scale = if a.font_scale.is_finite() { a.font_scale.clamp(0.8, 1.6) } else { 1.0 };

        self.widget.position = self.widget.position.and_then(Point::clamped);
    }
}

impl Commands {
    fn sanitize(&mut self) {
        self.disabled_builtins.retain(|name| CommandId::from_name(name).is_some());
        dedupe_by(&mut self.disabled_builtins, |n| n.clone());
        self.user.retain_mut(|c| {
            let keyword = folded(&c.keyword);
            let clashes = commands::BUILTINS.iter().any(|b| b.keywords.contains(&keyword.as_str()));
            c.sanitize() && !clashes
        });
        dedupe_by(&mut self.user, |c| folded(&c.keyword));
        self.user.truncate(MAX_ITEMS);
    }
}

impl UserCommand {
    fn sanitize(&mut self) -> bool {
        self.keyword = self.keyword.trim().to_string();
        if !valid_keyword(&self.keyword) {
            return false;
        }
        self.title = clean_text(&self.title, 100).unwrap_or_else(|| self.keyword.clone());
        match clean_text(&self.template, 1024) {
            Some(template) => {
                self.template = template;
                true
            }
            None => false,
        }
    }
}

impl CustomAction {
    fn sanitize(&mut self) -> bool {
        let Some(title) = clean_text(&self.title, 100) else { return false };
        let Some(program) = clean_text(&self.program, 1024) else { return false };
        let args = self.args.trim();
        if args.chars().count() > 2048 || args.chars().any(char::is_control) {
            return false;
        }
        self.title = title;
        self.program = program;
        self.args = args.to_string();
        chord(&mut self.hotkey, "");
        self.keyword = self.keyword.trim().to_string();
        if !self.keyword.is_empty() && !valid_keyword(&self.keyword) {
            self.keyword.clear();
        }
        true
    }
}

/// Migrates a document from `from` to the current version, in place. Returns true when it changed.
/// Version 0 (no `version` key) has the same field names as version 1.
fn migrate(map: &mut Map<String, Value>, from: u32) -> bool {
    if from >= CURRENT_VERSION {
        return false;
    }
    map.insert("version".into(), Value::from(CURRENT_VERSION));
    true
}

fn clean_language(s: &str) -> String {
    let t = s.trim();
    if !t.is_empty() && t.len() <= 16 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        t.to_string()
    } else {
        "en".to_string()
    }
}

fn chord(s: &mut String, default: &str) {
    if valid_chord(s.trim()) {
        *s = s.trim().to_string();
    } else {
        *s = default.to_string();
    }
}

const NAMED_KEYS: &[&str] = &[
    "tab",
    "space",
    "enter",
    "esc",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
];
const MODIFIERS: &[&str] = &["ctrl", "alt", "shift", "win"];

/// `Ctrl+Shift+G`, `Win+Alt+F`, `Tab`, `F12`. Empty is valid and means unbound. Modifiers are
/// `ctrl alt shift win` without repeats; the key is one letter or digit, a named key or `F1`..`F24`.
pub fn valid_chord(chord: &str) -> bool {
    if chord.is_empty() {
        return true;
    }
    let parts: Vec<&str> = chord.split('+').collect();
    let Some((key, mods)) = parts.split_last() else { return false };
    let key = key.to_ascii_lowercase();
    let function_key =
        key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n));
    let single = key.len() == 1 && key.bytes().all(|b| b.is_ascii_alphanumeric());
    if !(single || function_key || NAMED_KEYS.contains(&key.as_str())) {
        return false;
    }
    let mut seen: Vec<String> = Vec::new();
    mods.iter().all(|m| {
        let m = m.to_ascii_lowercase();
        let known = MODIFIERS.contains(&m.as_str()) && !seen.contains(&m);
        seen.push(m);
        known
    })
}

/// Drops empty names, names with path characters, and duplicates (case-insensitive).
fn sanitize_names(names: &mut Vec<String>) {
    let mut out: Vec<String> = names
        .iter()
        .filter_map(|s| clean_text(s, 260))
        .filter(|s| !s.contains(FORBIDDEN_NAME_CHARS))
        .collect();
    dedupe_by(&mut out, |s| folded(s));
    out.truncate(MAX_ITEMS);
    *names = out;
}

/// Keeps absolute drive or UNC paths only, without device namespaces, and drops duplicates.
fn sanitize_paths(paths: &mut Vec<String>) {
    // `D:/Photos` is the same folder, but Windows reports it as `D:\Photos`.
    let mut out: Vec<String> = paths
        .iter()
        .filter_map(|s| clean_text(s, 1024))
        .map(|p| p.replace('/', "\\"))
        .filter(|p| is_absolute_path(p))
        .collect();
    dedupe_by(&mut out, |p| folded(p.trim_end_matches('\\')));
    out.truncate(MAX_ITEMS);
    *paths = out;
}

/// The words the parser reads as its own filters before it looks at custom ones.
const BUILTIN_FILTERS: [&str; 15] = [
    "folder", "dir", "file", "doc", "pic", "video", "audio", "app", "recent", "fav", "ext", "size",
    "modified", "date", "dm",
];

/// The most custom filters that are kept.
pub const MAX_FILTERS: usize = MAX_ITEMS;

/// Why `keyword` (without the colon) can not be a new custom filter: it could never be typed, or it
/// would hide a built-in filter or a drive.
pub fn check_filter_keyword(keyword: &str) -> Result<(), &'static str> {
    let word = folded(keyword);
    filter_keyword_works(&word)?;
    if word.len() == 1 && word.as_bytes()[0].is_ascii_alphabetic() {
        return Err("One letter and a colon is a drive");
    }
    Ok(())
}

/// One letter is a drive only as the first word: `main c:` uses a filter `c`. So a file may have one.
fn filter_keyword_works(word: &str) -> Result<(), &'static str> {
    if !valid_keyword(word) || word.starts_with('-') || word.contains(['"', '\u{ff1a}']) {
        Err("A keyword has up to 32 characters, without spaces, colons or quotes")
    } else if BUILTIN_FILTERS.contains(&word) {
        Err("This keyword is a built-in filter")
    } else {
        Ok(())
    }
}

/// An extension as a custom filter stores it: `*.RS` is `rs`. `None`: not an extension.
pub fn clean_extension(text: &str) -> Option<String> {
    let folded = folded(text);
    let ext = folded.trim_start_matches(['*', '.']);
    let fits = !ext.is_empty() && ext.len() <= 16;
    (fits && ext.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))).then(|| ext.to_string())
}

fn sanitize_filters(filters: &mut Vec<CustomFilter>) {
    for f in filters.iter_mut() {
        f.keyword = folded(&f.keyword);
        f.exts = f.exts.iter().filter_map(|e| clean_extension(e)).collect();
        dedupe_by(&mut f.exts, |e| e.clone());
        sanitize_paths(&mut f.folders);
    }
    filters.retain(|f| {
        filter_keyword_works(&f.keyword).is_ok()
            && (!f.exts.is_empty() || f.dirs.is_some() || !f.folders.is_empty())
    });
    dedupe_by(filters, |f| f.keyword.clone());
    filters.truncate(MAX_FILTERS);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::testutil::TempDir;
    use std::fs;

    fn json(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }

    #[test]
    fn defaults_match_the_documented_values() {
        let s = Settings::default();
        assert_eq!(s.version, CURRENT_VERSION);
        assert_eq!(s.general.max_rows, 10);
        assert_eq!(s.general.language, "en");
        assert!(s.general.show_tray && !s.general.start_with_windows);
        assert!(s.general.launcher_position.is_none());
        assert!(s.hotkeys.double_ctrl && s.hotkeys.folder_menu && s.hotkeys.disable_in_fullscreen);
        assert_eq!(s.hotkeys.launcher, "");
        assert_eq!(s.hotkeys.quick_switch, "Ctrl+G");
        assert_eq!(s.explorer.enter_on_file, EnterOnFile::Open);
        assert!(s.explorer.type_to_search && s.explorer.desktop && s.explorer.dialogs);
        assert!(!s.explorer.auto_quick_switch);
        assert!(!s.index.system_drive && s.index.visited_folders && s.index.visited.is_empty());
        assert!(s.index.personal_folders.downloads && s.index.personal_folders.videos);
        assert!(!s.index.network_allowed && !s.index.removable_allowed);
        assert_eq!(s.index.exclusions.names, vec!["$Recycle.Bin", "System Volume Information"]);
        assert!(s.search.fuzzy && !s.search.show_hidden);
        assert_eq!(s.web.len(), 18);
        assert_eq!(s.appearance.font_scale, 1.0);
        assert_eq!(s.appearance.theme, Theme::System);
        assert!(s.privacy.history_enabled);
        assert!(!s.widget.enabled);
        assert!(s.updates.automatic);
        assert!(s.actions.is_empty());
    }

    #[test]
    fn an_old_file_without_the_drive_switches_gets_the_new_defaults() {
        // Written by 0.2.0: the index section has no `system_drive`, `personal_folders` or visited fields.
        let dir = TempDir::new("settings-index-old");
        let path = dir.file("settings.json");
        fs::write(
            &path,
            br#"{"version":1,"index":{"extra_folders":["\\\\nas\\media"],"removable_allowed":true}}"#,
        )
        .unwrap();
        let (loaded, note) = Settings::load(&path);
        assert_eq!(note, LoadNote::Loaded { from_version: 1, migrated: false });
        assert!(!loaded.index.system_drive, "the system drive is off unless the user chose it");
        assert_eq!(loaded.index.personal_folders, PersonalFolders::default(), "personal folders are on");
        assert!(loaded.index.visited_folders);
        assert!(loaded.index.removable_allowed && loaded.index.volumes.is_empty());
        assert_eq!(loaded.index.extra_folders, [r"\\nas\media"]);
    }

    #[test]
    fn hotkeys_written_before_the_folder_menu_keep_their_values() {
        // Written by 0.5.1.
        let map = persist::parse_object(&json(
            r#"{"version":1,"hotkeys":{"double_ctrl":false,"launcher":"Alt+F1"}}"#,
        ));
        let (s, _, _) = Settings::from_map(map.unwrap()).unwrap();
        assert!(!s.hotkeys.double_ctrl && s.hotkeys.folder_menu);
        assert_eq!(s.hotkeys.launcher, "Alt+F1");
    }

    #[test]
    fn the_drive_switches_round_trip_and_keep_an_explicit_choice() {
        let mut s = Settings::default();
        s.index.system_drive = true;
        s.index.personal_folders.desktop = false;
        s.index.visited = vec![VisitedFolder { path: r"D:\Work".into(), last_visit: 5 }];
        s.index.volumes = vec![VolumeSetting { key: 9, enabled: true, paused: false }];
        let back = Settings::import_bytes(&s.export_bytes().unwrap()).unwrap();
        assert!(back.index.system_drive && !back.index.personal_folders.desktop);
        assert!(back.index.visited.is_empty(), "visited folders are history and never exported");
        assert_eq!(s.index.visited.len(), 1, "the export does not change this PC's list");
        assert_eq!(back.index.volumes, s.index.volumes);
        let text = String::from_utf8(s.export_bytes().unwrap()).unwrap();
        assert!(text.contains("\"system_drive\": true") && text.contains("\"desktop\": false"), "{text}");
        assert!(text.contains("\"visited\": []"), "the export has no visited folders: {text}");
    }

    #[test]
    fn empty_object_equals_defaults() {
        let dir = TempDir::new("settings-empty");
        let path = dir.file("settings.json");
        fs::write(&path, b"{}").unwrap();
        let (loaded, note) = Settings::load(&path);
        assert_eq!(loaded, Settings::default());
        assert_eq!(note, LoadNote::Loaded { from_version: 0, migrated: true });
    }

    #[test]
    fn missing_file_gives_defaults_and_note() {
        let dir = TempDir::new("settings-missing");
        let (s, note) = Settings::load(&dir.file("settings.json"));
        assert_eq!(s, Settings::default());
        assert_eq!(note, LoadNote::Missing);
    }

    #[test]
    fn partial_file_keeps_given_values_and_defaults_the_rest() {
        let map = persist::parse_object(&json(
            r#"{"version":1,"general":{"max_rows":12},"appearance":{"theme":"dark"},"unknown":{"x":1}}"#,
        ))
        .unwrap();
        let (mut s, _, migrated) = Settings::from_map(map).unwrap();
        s.validate();
        assert!(!migrated);
        assert_eq!(s.general.max_rows, 12);
        assert_eq!(s.appearance.theme, Theme::Dark);
        assert_eq!(s.hotkeys, Hotkeys::default());
    }

    #[test]
    fn unknown_enum_values_fall_back_to_defaults() {
        let map = persist::parse_object(&json(
            r#"{"appearance":{"theme":"neon","density":"huge"},"explorer":{"enter_on_file":"explode"},"actions":[{"title":"t","program":"p","scope":"weird"}]}"#,
        ))
        .unwrap();
        let (s, _, _) = Settings::from_map(map).unwrap();
        assert_eq!(s.appearance.theme, Theme::System);
        assert_eq!(s.appearance.density, Density::Comfortable);
        assert_eq!(s.explorer.enter_on_file, EnterOnFile::Open);
        assert_eq!(s.actions[0].scope, ActionScope::Any);
    }

    #[test]
    fn corrupt_file_is_moved_aside_and_never_lost() {
        let dir = TempDir::new("settings-corrupt");
        let path = dir.file("settings.json");
        let garbage = b"{ this is not json";
        fs::write(&path, garbage).unwrap();
        let (s, note) = Settings::load(&path);
        assert_eq!(s, Settings::default());
        let LoadNote::Corrupt { moved_to: Some(moved), .. } = note else { panic!("expected a moved file") };
        assert_eq!(moved.file_name().unwrap(), "settings.corrupt-1.json");
        assert_eq!(fs::read(&moved).unwrap(), garbage);
        assert!(!path.exists());

        fs::write(&path, b"[]").unwrap();
        let (_, note) = Settings::load(&path);
        assert!(
            matches!(note, LoadNote::Corrupt { moved_to: Some(ref p), .. } if p.ends_with("settings.corrupt-2.json"))
        );
    }

    #[test]
    fn wrong_types_make_the_file_corrupt_not_a_panic() {
        for body in [
            r#"{"general":{"max_rows":"ten"}}"#,
            r#"{"general":{"max_rows":-1}}"#,
            r#"{"hotkeys":{"excluded_apps":"notalist"}}"#,
            r#"{"web":[{"keyword":5}]}"#,
            r#"{"version":"1","general":null}"#,
            r#"{"general":{"max_rows":1e400}}"#,
        ] {
            let dir = TempDir::new("settings-types");
            let path = dir.file("settings.json");
            fs::write(&path, body).unwrap();
            let (s, note) = Settings::load(&path);
            assert_eq!(s, Settings::default(), "{body}");
            assert!(matches!(note, LoadNote::Corrupt { moved_to: Some(_), .. }), "{body}: {note:?}");
            assert!(!path.exists(), "{body}: the original must be moved, not kept in place");
        }
    }

    #[test]
    fn hostile_deep_nesting_is_rejected_by_the_parser() {
        let dir = TempDir::new("settings-deep");
        let path = dir.file("settings.json");
        let body = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
        fs::write(&path, body).unwrap();
        let (s, note) = Settings::load(&path);
        assert_eq!(s, Settings::default());
        assert!(matches!(note, LoadNote::Corrupt { .. }));
    }

    #[test]
    fn bom_is_accepted_and_oversize_file_is_quarantined() {
        let dir = TempDir::new("settings-bom");
        let path = dir.file("settings.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"general":{"max_rows":9}}"#);
        fs::write(&path, &bytes).unwrap();
        let (s, note) = Settings::load(&path);
        assert_eq!(s.general.max_rows, 9);
        assert!(matches!(note, LoadNote::Loaded { .. }));

        let big = vec![b' '; MAX_FILE_BYTES as usize + 1];
        fs::write(&path, &big).unwrap();
        let (_, note) = Settings::load(&path);
        assert!(matches!(note, LoadNote::Corrupt { .. }));
    }

    #[test]
    fn validate_clamps_ranges() {
        let mut s = Settings::default();
        s.general.max_rows = 99;
        s.appearance.font_scale = 9.0;
        s.general.launcher_position = Some(Point { x: -1.0, y: 2.0 });
        s.validate();
        assert_eq!(s.general.max_rows, 12);
        assert_eq!(s.appearance.font_scale, 1.6);
        assert_eq!(s.general.launcher_position, Some(Point { x: 0.0, y: 1.0 }));

        s.general.max_rows = 0;
        s.appearance.font_scale = f32::NAN;
        s.general.launcher_position = Some(Point { x: f32::NAN, y: 0.5 });
        s.validate();
        assert_eq!(s.general.max_rows, 8);
        assert_eq!(s.appearance.font_scale, 1.0);
        assert_eq!(s.general.launcher_position, None);

        s.appearance.font_scale = 0.1;
        s.validate();
        assert_eq!(s.appearance.font_scale, 0.8);
    }

    #[test]
    fn validate_resets_invalid_chords_to_defaults() {
        let mut s = Settings::default();
        s.hotkeys.quick_switch = "Ctrl+Ctrl+G".into();
        s.hotkeys.search_folder = "Alt+".into();
        s.hotkeys.launcher = "Alt+Space".into();
        s.validate();
        assert_eq!(s.hotkeys.quick_switch, "Ctrl+G");
        assert_eq!(s.hotkeys.search_folder, "");
        assert_eq!(s.hotkeys.launcher, "Alt+Space");
    }

    #[test]
    fn chord_grammar() {
        for ok in ["", "Ctrl+G", "Win+Alt+F", "Tab", "Shift+F12", "ctrl+shift+1", "Alt+PageDown"] {
            assert!(valid_chord(ok), "{ok}");
        }
        for bad in
            ["Ctrl+", "+", "Ctrl+Ctrl+G", "Foo+G", "G+Ctrl", "Ctrl+F25", "Ctrl+ab", "Ctrl+G+H", "Ctrl;G"]
        {
            assert!(!valid_chord(bad), "{bad}");
        }
    }

    #[test]
    fn lists_are_cleaned_deduped_and_filtered() {
        let mut s = Settings::default();
        s.index.volumes = vec![
            VolumeSetting { key: 7, enabled: false, paused: false },
            VolumeSetting { key: 7, enabled: true, paused: true },
        ];
        s.index.extra_folders = vec![
            r"E:\Shared".into(),
            r"e:\shared\".into(),
            "e:/shared".into(),
            "relative".into(),
            r"\\?\C:\device".into(),
            r"\\nas\media".into(),
            "   ".into(),
        ];
        s.index.exclusions.names = vec!["node_modules".into(), "NODE_MODULES".into(), "bad/name".into()];
        s.hotkeys.excluded_apps = vec!["Game.exe".into(), "game.exe".into(), r"C:\x\y.exe".into()];
        s.validate();
        assert_eq!(s.index.volumes.len(), 1);
        assert!(!s.index.volumes[0].enabled && !s.index.volumes[0].paused, "first entry wins");
        assert_eq!(s.index.extra_folders, vec![r"E:\Shared", r"\\nas\media"]);
        assert_eq!(s.index.exclusions.names, vec!["node_modules"]);
        assert_eq!(s.hotkeys.excluded_apps, vec!["Game.exe"]);
    }

    #[test]
    fn custom_filters_are_normalised() {
        let mut s = Settings::default();
        s.search.custom_filters = vec![
            CustomFilter {
                keyword: "SRC".into(),
                exts: vec![".RS".into(), "rs".into(), "a b".into()],
                dirs: None,
                folders: vec![],
            },
            CustomFilter { keyword: "bad:key".into(), exts: vec!["rs".into()], dirs: None, folders: vec![] },
            CustomFilter { keyword: "empty".into(), exts: vec![], dirs: None, folders: vec![] },
        ];
        s.validate();
        assert_eq!(s.search.custom_filters.len(), 1);
        assert_eq!(s.search.custom_filters[0].keyword, "src");
        assert_eq!(s.search.custom_filters[0].exts, vec!["rs"]);
    }

    fn filter(keyword: &str, ext: &str) -> CustomFilter {
        CustomFilter { keyword: keyword.into(), exts: vec![ext.into()], dirs: None, folders: vec![] }
    }

    #[test]
    fn custom_filters_can_not_hide_a_built_in_or_a_drive() {
        for name in BUILTIN_FILTERS {
            // The parser does read the word as its own: a custom filter of that name does nothing.
            let context = search_core::parser::ParseContext {
                custom_filters: vec![filter(name, "zzz")],
                ..Default::default()
            };
            let query = search_core::parser::parse(&format!("x {name}:"), &context).unwrap();
            assert!(!query.filters.exts.iter().any(|e| e == "zzz"), "{name}");
            assert!(check_filter_keyword(&name.to_uppercase()).is_err(), "{name}");
        }
        for bad in ["", "c", "a b", "a:b", "a\u{ff1a}b", "-x", "a\"b"] {
            assert!(check_filter_keyword(bad).is_err(), "{bad:?}");
        }
        for good in ["src", "c++", "3", "docs"] {
            assert_eq!(check_filter_keyword(good), Ok(()), "{good}");
        }
        assert_eq!(clean_extension(" *.C++ ").as_deref(), Some("c++"));
        assert_eq!(clean_extension("tar.gz").as_deref(), Some("tar.gz"));
        assert_eq!(clean_extension("a/b"), None);
    }

    #[test]
    fn a_filter_of_one_letter_from_a_file_is_kept_and_works() {
        let mut s = Settings::default();
        s.search.custom_filters = vec![filter("c", "h"), filter("doc", "zzz")];
        s.validate();
        assert_eq!(s.search.custom_filters, [filter("c", "h")]);
        let context = search_core::parser::ParseContext {
            custom_filters: s.search.custom_filters,
            ..Default::default()
        };
        let query = search_core::parser::parse("main c:", &context).unwrap();
        assert_eq!(query.filters.exts, ["h"]);
    }

    #[test]
    fn custom_filters_are_saved_exported_imported_and_absent_in_old_files() {
        let dir = TempDir::new("settings-filters");
        let path = dir.file("settings.json");
        fs::write(&path, br#"{"version":1,"search":{"fuzzy":false}}"#).unwrap();
        let (mut s, note) = Settings::load(&path);
        assert_eq!(note, LoadNote::Loaded { from_version: 1, migrated: false });
        assert!(s.search.custom_filters.is_empty() && !s.search.fuzzy);

        s.search.custom_filters = vec![filter("src", "rs")];
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path).0, s);
        assert_eq!(Settings::import_bytes(&s.export_bytes().unwrap()).unwrap(), s);
    }

    #[test]
    fn web_keywords_drop_bad_entries_and_duplicates() {
        let mut s = Settings::default();
        s.web.push(WebKeyword {
            keyword: "G".into(),
            name: "dup".into(),
            url_template: "https://x.example/{query}".into(),
            home_url: None,
            enabled: true,
        });
        s.web.push(WebKeyword {
            keyword: "evil".into(),
            name: "e".into(),
            url_template: "javascript:{query}".into(),
            home_url: None,
            enabled: true,
        });
        s.validate();
        assert_eq!(s.web.iter().filter(|k| k.keyword == "g" || k.keyword == "G").count(), 1);
        assert!(s.web.iter().all(|k| k.keyword != "evil"));
        assert!(s.web.iter().all(WebKeyword::is_usable));
    }

    #[test]
    fn commands_drop_unknown_builtins_and_keyword_clashes() {
        let mut s = Settings::default();
        s.commands.disabled_builtins = vec!["lock".into(), "lock".into(), "nope".into()];
        s.commands.user = vec![
            UserCommand {
                keyword: "edit".into(),
                title: "".into(),
                template: "notepad {path}".into(),
                ..Default::default()
            },
            UserCommand {
                keyword: "lock".into(),
                title: "x".into(),
                template: "x".into(),
                ..Default::default()
            },
            UserCommand {
                keyword: "bad key".into(),
                title: "x".into(),
                template: "x".into(),
                ..Default::default()
            },
            UserCommand {
                keyword: "empty".into(),
                title: "x".into(),
                template: "a\nb".into(),
                ..Default::default()
            },
        ];
        s.validate();
        assert_eq!(s.commands.disabled_builtins, vec!["lock"]);
        assert_eq!(s.disabled_commands(), vec![CommandId::Lock]);
        assert_eq!(s.commands.user.len(), 1);
        assert_eq!(s.commands.user[0].title, "edit", "empty title falls back to the keyword");
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn custom_actions_are_checked() {
        let mut s = Settings::default();
        s.actions = vec![
            CustomAction {
                title: "Open".into(),
                program: "code.exe".into(),
                args: " {path} ".into(),
                hotkey: "Ctrl+Shift+O".into(),
                keyword: "Code".into(),
                ..Default::default()
            },
            CustomAction { title: "".into(), program: "x.exe".into(), ..Default::default() },
            CustomAction { title: "NoProg".into(), program: " ".into(), ..Default::default() },
            CustomAction {
                title: "Newline".into(),
                program: "p.exe".into(),
                args: "a\nb".into(),
                ..Default::default()
            },
            CustomAction {
                title: "Bad hotkey".into(),
                program: "p.exe".into(),
                hotkey: "Ctrl+".into(),
                keyword: "bad key".into(),
                ..Default::default()
            },
            CustomAction {
                title: "Dup".into(),
                program: "p2.exe".into(),
                keyword: "code".into(),
                ..Default::default()
            },
        ];
        s.validate();
        assert_eq!(s.actions.len(), 2);
        assert_eq!(s.actions[0].args, "{path}");
        assert_eq!(s.actions[1].title, "Bad hotkey");
        assert_eq!(s.actions[1].hotkey, "");
        assert_eq!(s.actions[1].keyword, "");
    }

    #[test]
    fn list_lengths_are_capped() {
        let mut s = Settings::default();
        s.index.extra_folders = (0..1000).map(|i| format!(r"C:\folder{i}")).collect();
        s.actions = (0..1000)
            .map(|i| CustomAction { title: format!("a{i}"), program: "p.exe".into(), ..Default::default() })
            .collect();
        s.validate();
        assert_eq!(s.index.extra_folders.len(), MAX_ITEMS);
        assert_eq!(s.actions.len(), MAX_ITEMS);
    }

    #[test]
    fn save_is_atomic_and_round_trips() {
        let dir = TempDir::new("settings-save");
        let path = dir.file("settings.json");
        fs::write(&path, b"{\"general\":{\"max_rows\":8}}").unwrap();
        let mut s = Settings::default();
        s.general.max_rows = 11;
        s.save(&path).unwrap();
        let (loaded, note) = Settings::load(&path);
        assert_eq!(loaded.general.max_rows, 11);
        assert_eq!(note, LoadNote::Loaded { from_version: 1, migrated: false });
        let files: Vec<String> = fs::read_dir(dir.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, vec!["settings.json".to_string()], "no temporary files left behind");
    }

    #[test]
    fn save_writes_a_validated_copy() {
        let dir = TempDir::new("settings-save-valid");
        let path = dir.file("settings.json");
        let mut s = Settings::default();
        s.general.max_rows = 500;
        s.save(&path).unwrap();
        let (loaded, _) = Settings::load(&path);
        assert_eq!(loaded.general.max_rows, 12);
        assert_eq!(s.general.max_rows, 500, "the caller's copy is untouched");
    }

    #[test]
    fn migration_from_missing_version_sets_current() {
        let mut map = Map::new();
        assert!(migrate(&mut map, 0));
        assert_eq!(map.get("version"), Some(&Value::from(CURRENT_VERSION)));
        assert!(!migrate(&mut map, CURRENT_VERSION));
    }

    #[test]
    fn newer_file_version_loads_and_is_reported() {
        let dir = TempDir::new("settings-newer");
        let path = dir.file("settings.json");
        fs::write(&path, br#"{"version":7,"general":{"max_rows":9},"future":true}"#).unwrap();
        let (s, note) = Settings::load(&path);
        assert_eq!(s.general.max_rows, 9);
        assert_eq!(s.version, CURRENT_VERSION);
        assert_eq!(note, LoadNote::Loaded { from_version: 7, migrated: false });
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn import_limits_and_disarming() {
        let mut s = Settings::default();
        s.actions = vec![CustomAction {
            title: "Run".into(),
            program: "calc.exe".into(),
            enabled: true,
            ..Default::default()
        }];
        s.commands.user = vec![UserCommand {
            keyword: "x".into(),
            title: "x".into(),
            template: "cmd".into(),
            enabled: true,
            ..Default::default()
        }];
        let bytes = s.export_bytes().unwrap();
        let imported = Settings::import_bytes(&bytes).unwrap();
        assert!(!imported.actions[0].enabled, "imported actions arrive disabled");
        assert!(!imported.commands.user[0].enabled, "imported commands arrive disabled");
        assert_eq!(imported.actions[0].program, "calc.exe", "the data itself is kept");

        let too_big = vec![b' '; MAX_FILE_BYTES as usize + 1];
        assert_eq!(
            Settings::import_bytes(&too_big),
            Err(ImportError::TooLarge { max_bytes: MAX_FILE_BYTES })
        );
        assert!(matches!(Settings::import_bytes(b"[]"), Err(ImportError::Invalid(_))));
        assert!(matches!(Settings::import_bytes(b"{nope"), Err(ImportError::Invalid(_))));
    }

    #[test]
    fn import_file_refuses_large_files_without_reading_them_all() {
        let dir = TempDir::new("settings-import");
        let path = dir.file("big.json");
        fs::write(&path, vec![b' '; MAX_FILE_BYTES as usize + 10]).unwrap();
        assert!(matches!(Settings::import_file(&path), Err(ImportError::TooLarge { .. })));
        let ok = dir.file("ok.json");
        fs::write(&ok, br#"{"general":{"max_rows":8}}"#).unwrap();
        assert_eq!(Settings::import_file(&ok).unwrap().general.max_rows, 8);
        assert!(matches!(Settings::import_file(&dir.file("missing.json")), Err(ImportError::Invalid(_))));
    }

    #[test]
    fn hostile_strings_do_not_survive_validation() {
        let mut s = Settings::default();
        s.general.language = "en\u{0}<script>".into();
        s.explorer.excluded_apps = vec!["ok.exe".into(), "a\u{7}b.exe".into(), "..\\evil.exe".into()];
        s.validate();
        assert_eq!(s.general.language, "en");
        assert_eq!(s.explorer.excluded_apps, vec!["ok.exe"]);
    }
}
