//! What the settings window shows and does with `Settings`, without any window.
use launcher_core::commands::BUILTINS;
use launcher_core::settings::{
    check_filter_keyword, clean_extension, valid_chord, Dragging, EnterOnFile, Rgb, Settings, Theme,
    UserCommand, MAX_FILTERS,
};
use launcher_core::web::{host, WebKeyword, QUERY_PLACEHOLDER};
use search_core::parser::CustomFilter;
use search_core::text::fold;
use slint::platform::Key;
use windows_platform::input::Hotkey;

use crate::app::ACCENTS;
use crate::exec::MENU;
use crate::{HotkeyModifiers, KeywordRow, MenuRow, SettingsData};

const LAUNCHER_ROWS: [u32; 3] = [8, 10, 12];
const BAR_ROWS: [u32; 3] = [6, 8, 10];
const TEXT_SIZES: [f32; 4] = [0.9, 1.0, 1.15, 1.3];

fn nearest_rows(options: [u32; 3], value: u32) -> i32 {
    (0..3).min_by_key(|&i| options[i].abs_diff(value)).unwrap_or(0) as i32
}

fn text_size(scale: f32) -> i32 {
    let distance = |i: &usize| (TEXT_SIZES[*i] - scale).abs();
    (0..TEXT_SIZES.len()).min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or(1) as i32
}

/// -1: a colour that is none of the presets, for example from an imported file.
fn accent_index(accent: Option<Rgb>) -> i32 {
    match accent {
        None => 0,
        Some(c) => ACCENTS.iter().position(|&a| a == (c.r, c.g, c.b)).map_or(-1, |i| i as i32 + 1),
    }
}

pub fn to_ui(s: &Settings) -> SettingsData {
    SettingsData {
        start_with_windows: s.general.start_with_windows,
        double_ctrl: s.hotkeys.double_ctrl,
        double_ctrl_again_deep: s.hotkeys.double_ctrl_again_deep,
        folder_menu: s.hotkeys.folder_menu,
        pause_in_fullscreen: s.hotkeys.disable_in_fullscreen,
        close_on_blur: s.general.close_on_blur,
        show_widget: s.widget.enabled,
        fuzzy: s.search.fuzzy,
        show_hidden: s.search.show_hidden,
        search_apps: s.search.apps,
        calculator: s.search.calculator,
        show_suggestions: s.search.suggestions,
        launcher_rows: nearest_rows(LAUNCHER_ROWS, s.general.max_rows),
        type_to_search: s.explorer.type_to_search,
        type_on_desktop: s.explorer.desktop,
        type_in_dialogs: s.explorer.dialogs,
        auto_quick_switch: s.explorer.auto_quick_switch,
        enter_selects: s.explorer.enter_on_file == EnterOnFile::Select,
        bar_rows: nearest_rows(BAR_ROWS, s.explorer.max_rows),
        index_removable: s.index.removable_allowed,
        index_personal_downloads: s.index.personal_folders.downloads,
        index_personal_desktop: s.index.personal_folders.desktop,
        index_personal_documents: s.index.personal_folders.documents,
        index_personal_pictures: s.index.personal_folders.pictures,
        index_personal_music: s.index.personal_folders.music,
        index_personal_videos: s.index.personal_folders.videos,
        index_visited: s.index.visited_folders,
        index_smart: s.index.smart_folders,
        theme: match s.appearance.theme {
            Theme::System => 0,
            Theme::Light => 1,
            Theme::Dark => 2,
            Theme::Glass => 3,
        },
        always_checkboxes: s.appearance.always_checkboxes,
        full_actions: s.appearance.full_actions,
        dragging: match s.general.dragging {
            Dragging::Windows => 0,
            Dragging::Copy => 1,
            Dragging::Move => 2,
        },
        accent: accent_index(s.appearance.accent),
        text_size: text_size(s.appearance.font_scale),
        remember_history: s.privacy.history_enabled,
        update_automatically: s.updates.automatic,
    }
}

pub fn from_ui(d: &SettingsData, s: &mut Settings) {
    // Choices with fewer options than the stored value are only written when the choice changed.
    let before = to_ui(s);
    s.general.start_with_windows = d.start_with_windows;
    s.hotkeys.double_ctrl = d.double_ctrl;
    s.hotkeys.double_ctrl_again_deep = d.double_ctrl_again_deep;
    s.hotkeys.folder_menu = d.folder_menu;
    s.hotkeys.disable_in_fullscreen = d.pause_in_fullscreen;
    s.general.close_on_blur = d.close_on_blur;
    s.widget.enabled = d.show_widget;
    s.search.fuzzy = d.fuzzy;
    s.search.show_hidden = d.show_hidden;
    s.search.apps = d.search_apps;
    s.search.calculator = d.calculator;
    s.search.suggestions = d.show_suggestions;
    s.explorer.type_to_search = d.type_to_search;
    s.explorer.desktop = d.type_on_desktop;
    s.explorer.dialogs = d.type_in_dialogs;
    s.explorer.auto_quick_switch = d.auto_quick_switch;
    s.explorer.enter_on_file = if d.enter_selects { EnterOnFile::Select } else { EnterOnFile::Open };
    s.index.removable_allowed = d.index_removable;
    let p = &mut s.index.personal_folders;
    (p.downloads, p.desktop, p.documents) =
        (d.index_personal_downloads, d.index_personal_desktop, d.index_personal_documents);
    (p.pictures, p.music, p.videos) =
        (d.index_personal_pictures, d.index_personal_music, d.index_personal_videos);
    s.index.visited_folders = d.index_visited;
    s.index.smart_folders = d.index_smart;
    s.privacy.history_enabled = d.remember_history;
    s.updates.automatic = d.update_automatically;
    s.appearance.always_checkboxes = d.always_checkboxes;
    s.appearance.full_actions = d.full_actions;
    s.general.dragging = match d.dragging {
        1 => Dragging::Copy,
        2 => Dragging::Move,
        _ => Dragging::Windows,
    };
    s.appearance.theme = match d.theme {
        1 => Theme::Light,
        2 => Theme::Dark,
        3 => Theme::Glass,
        _ => Theme::System,
    };
    if d.launcher_rows != before.launcher_rows {
        if let Some(&rows) = LAUNCHER_ROWS.get(d.launcher_rows as usize) {
            s.general.max_rows = rows;
        }
    }
    if d.bar_rows != before.bar_rows {
        if let Some(&rows) = BAR_ROWS.get(d.bar_rows as usize) {
            s.explorer.max_rows = rows;
        }
    }
    if d.text_size != before.text_size {
        if let Some(&scale) = TEXT_SIZES.get(d.text_size as usize) {
            s.appearance.font_scale = scale;
        }
    }
    if d.accent != before.accent {
        if d.accent == 0 {
            s.appearance.accent = None;
        } else if let Some(&(r, g, b)) = ACCENTS.get((d.accent - 1) as usize) {
            s.appearance.accent = Some(Rgb { r, g, b });
        }
    }
}

// The short menu ---------------------------------------------------------------------------------

/// Every action that the short menu can have: the ones in it first, in their order.
fn menu(s: &Settings) -> Vec<(&'static str, &'static str, bool)> {
    let chosen = &s.appearance.menu;
    if chosen.is_empty() {
        return MENU.to_vec();
    }
    let inside = chosen.iter().filter_map(|c| MENU.iter().find(|m| m.0 == c));
    let rest = MENU.iter().filter(|m| !chosen.iter().any(|c| c == m.0));
    inside.map(|m| (m.0, m.1, true)).chain(rest.map(|m| (m.0, m.1, false))).collect()
}

pub fn menu_rows(s: &Settings) -> Vec<MenuRow> {
    menu(s).into_iter().map(|(_, label, on)| MenuRow { label: label.into(), on }).collect()
}

/// `change` gets the ids and whether they are in the menu, in the order of the rows.
pub fn change_menu(s: &mut Settings, change: impl FnOnce(&mut Vec<(&'static str, bool)>)) {
    let mut rows: Vec<_> = menu(s).into_iter().map(|(id, _, on)| (id, on)).collect();
    change(&mut rows);
    // Without any it is only "Open", which an empty list would not say.
    if rows.iter().any(|r| r.1) {
        s.appearance.menu = rows.into_iter().filter(|r| r.1).map(|r| r.0.to_string()).collect();
    }
}

// Folders, exclusions and programs ------------------------------------------------------------------

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn trimmed(text: &str) -> &str {
    text.trim().trim_matches('"').trim()
}

fn is_network(path: &str) -> bool {
    path.starts_with(r"\\")
}

/// `D:\...` or `\\server\share`, without device namespaces.
fn is_full_path(path: &str) -> bool {
    let b = path.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    let share = is_network(path) && path.len() > 2 && !matches!(b[2], b'\\' | b'?' | b'.');
    drive || share
}

fn add_path(list: &mut Vec<String>, path: &str) -> Result<(), &'static str> {
    let bare = |p: &str| p.trim_end_matches(['\\', '/']).to_lowercase();
    if list.iter().any(|p| bare(p) == bare(path)) {
        return Err("Already in the list");
    }
    list.push(path.to_string());
    Ok(())
}

pub fn add_folder(s: &mut Settings, text: &str) -> Result<(), &'static str> {
    let path = trimmed(text);
    if !is_full_path(path) {
        return Err(r"Type a full path, for example D:\Photos");
    }
    add_path(&mut s.index.extra_folders, path)
}

/// Paths first, then names: the order of the list in the window.
pub fn exclusions(s: &Settings) -> impl Iterator<Item = &String> {
    s.index.exclusions.paths.iter().chain(&s.index.exclusions.names)
}

pub fn add_exclusion(s: &mut Settings, text: &str) -> Result<(), &'static str> {
    let text = trimmed(text);
    if is_full_path(text) {
        add_path(&mut s.index.exclusions.paths, text)
    } else if text.is_empty() || text.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        Err("Type a full path or a folder name without slashes")
    } else if s.index.exclusions.names.iter().any(|n| same(n, text)) {
        Err("Already in the list")
    } else {
        s.index.exclusions.names.push(text.to_string());
        Ok(())
    }
}

pub fn remove_exclusion(s: &mut Settings, index: usize) {
    let e = &mut s.index.exclusions;
    if index < e.paths.len() {
        e.paths.remove(index);
    } else if index - e.paths.len() < e.names.len() {
        e.names.remove(index - e.paths.len());
    }
}

/// Programs that either list names.
pub fn programs(s: &Settings) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in s.hotkeys.excluded_apps.iter().chain(&s.explorer.excluded_apps) {
        if !out.iter().any(|n| same(n, name)) {
            out.push(name.clone());
        }
    }
    out
}

pub fn add_program(s: &mut Settings, text: &str) -> Result<(), &'static str> {
    let name = trimmed(text).rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase();
    if name.is_empty() || name.contains([':', '*', '?', '"', '<', '>', '|']) {
        return Err("Type a program name, for example totalcmd64.exe");
    }
    let name = if name.contains('.') { name } else { format!("{name}.exe") };
    if programs(s).iter().any(|n| same(n, &name)) {
        return Err("Already in the list");
    }
    s.hotkeys.excluded_apps.push(name.clone());
    s.explorer.excluded_apps.push(name);
    Ok(())
}

pub fn remove_program(s: &mut Settings, index: usize) {
    let Some(name) = programs(s).into_iter().nth(index) else { return };
    s.hotkeys.excluded_apps.retain(|n| !same(n, &name));
    s.explorer.excluded_apps.retain(|n| !same(n, &name));
}

/// What an imported file may change, and a text that says what it may not. A file can not record
/// more than before (history, exclusions), start Fynder with Windows, make it connect to a network
/// folder or send a web search somewhere new without the user turning that on.
pub fn adopt(current: &Settings, mut new: Settings) -> (Settings, String) {
    let mut notes = vec!["Settings imported.".to_string()];
    // Drive switches are keyed to this PC.
    new.index.volumes = current.index.volumes.clone();
    // Indexing the drive of Windows is a choice of this PC: an import never adds it.
    if new.index.system_drive != current.index.system_drive {
        new.index.system_drive = current.index.system_drive;
        notes.push("The system drive setting was not changed.".to_string());
    }
    // Folders the user stayed in are this PC's history, and indexing them is a choice of this PC.
    new.index.visited = current.index.visited.clone();
    if new.index.visited_folders != current.index.visited_folders {
        new.index.visited_folders = current.index.visited_folders;
        notes.push("Index folders I open was not changed.".to_string());
    }

    let count = new.index.extra_folders.len();
    let known = &current.index.extra_folders;
    new.index.extra_folders.retain(|f| !is_network(f) || known.iter().any(|k| same(k, f)));
    if new.index.extra_folders.len() != count {
        notes.push("Network folders were left out.".to_string());
    }

    // Current entries first, so that a full list never loses one of them.
    let union = |old: &[String], new: &[String]| {
        let mut all = old.to_vec();
        all.extend(new.iter().filter(|n| !old.iter().any(|o| same(o, n))).cloned());
        all
    };
    let (old, imported) = (&current.index.exclusions, &mut new.index.exclusions);
    imported.paths = union(&old.paths, &imported.paths);
    imported.names = union(&old.names, &imported.names);

    if new.privacy != current.privacy {
        new.privacy = current.privacy.clone();
        notes.push("Your history setting was kept.".to_string());
    }
    if new.general.start_with_windows != current.general.start_with_windows {
        new.general.start_with_windows = current.general.start_with_windows;
        notes.push("Start with Windows was not changed.".to_string());
    }

    // An import can turn automatic updates off, never on.
    if new.updates.automatic && !current.updates.automatic {
        new.updates.automatic = false;
        notes.push("Automatic updates stay off.".to_string());
    }

    let mut waiting = 0;
    for k in &mut new.web {
        let known = current.web.iter().find(|c| {
            same(&c.keyword, &k.keyword) && c.url_template == k.url_template && c.home_url == k.home_url
        });
        match known {
            // Importing the same file twice must not switch on what waits for the user.
            Some(c) => k.enabled &= c.enabled,
            None => {
                k.enabled = false;
                waiting += 1;
            }
        }
    }
    if waiting > 0 {
        let what = if waiting == 1 { "web keyword is" } else { "web keywords are" };
        notes.push(format!("{waiting} new or changed {what} off until you turn them on."));
    }
    if !new.commands.user.is_empty() || !new.actions.is_empty() {
        notes.push("Custom commands are off until you turn them on.".to_string());
    }
    (new, notes.join(" "))
}

// Hotkeys -------------------------------------------------------------------------------------------

pub const HOTKEYS: [(&str, &str); 4] = [
    ("Launcher", "Opens or closes the search box."),
    ("Deep search", "Opens the full result table."),
    ("Search this folder", "Searches the folder that is open in Explorer."),
    ("Quick Switch", "In Open and Save dialogs, goes to the folder open in Explorer."),
];

pub fn hotkey(s: &Settings, row: usize) -> &str {
    let h = &s.hotkeys;
    [&h.launcher, &h.deep_search, &h.search_folder, &h.quick_switch].get(row).map_or("", |k| k.as_str())
}

pub fn set_hotkey(s: &mut Settings, row: usize, keys: &str) {
    let h = &mut s.hotkeys;
    let field = match row {
        0 => &mut h.launcher,
        1 => &mut h.deep_search,
        2 => &mut h.search_folder,
        3 => &mut h.quick_switch,
        _ => return,
    };
    *field = keys.to_string();
}

/// The row that already has this combination.
pub fn hotkey_taken(s: &Settings, row: usize, keys: &str) -> Option<usize> {
    let wanted: Hotkey = keys.parse().ok()?;
    (0..HOTKEYS.len()).find(|&i| i != row && hotkey(s, i).parse() == Ok(wanted))
}

pub fn hotkey_problem(s: &Settings, row: usize, refused: bool) -> String {
    let keys = hotkey(s, row);
    if keys.is_empty() {
        String::new()
    } else if !valid_chord(keys) || keys.parse::<Hotkey>().is_err() {
        "Not a valid shortcut".into()
    } else if let Some(other) = hotkey_taken(s, row, keys) {
        format!("Same as {}", HOTKEYS[other].0)
    } else if refused {
        "Used by another program".into()
    } else {
        String::new()
    }
}

fn key_name(text: &str, ctrl: bool, shift: bool) -> Option<String> {
    let mut chars = text.chars();
    let (c, None) = (chars.next()?, chars.next()) else { return None };
    let named = [
        (Key::Space, "Space"),
        (Key::Return, "Enter"),
        (Key::Tab, "Tab"),
        (Key::Backtab, "Tab"),
        (Key::Backspace, "Backspace"),
        (Key::Delete, "Delete"),
        (Key::Insert, "Insert"),
        (Key::Home, "Home"),
        (Key::End, "End"),
        (Key::PageUp, "PageUp"),
        (Key::PageDown, "PageDown"),
        (Key::UpArrow, "Up"),
        (Key::DownArrow, "Down"),
        (Key::LeftArrow, "Left"),
        (Key::RightArrow, "Right"),
    ];
    if let Some((_, name)) = named.into_iter().find(|(key, _)| char::from(*key) == c) {
        return Some(name.into());
    }
    let (first, last) = (char::from(Key::F1), char::from(Key::F24));
    if (first..=last).contains(&c) {
        return Some(format!("F{}", u32::from(c) - u32::from(first) + 1));
    }
    if c.is_ascii_alphanumeric() {
        return Some(c.to_ascii_uppercase().into());
    }
    // Ctrl turns letters into control characters, Shift turns digits into symbols (US layout).
    if ctrl && ('\u{1}'..='\u{1a}').contains(&c) {
        return Some(char::from(b'A' + c as u8 - 1).into());
    }
    if shift {
        return ")!@#$%^&*(".chars().position(|s| s == c).map(|i| i.to_string());
    }
    None
}

/// `Ctrl+Shift+G` from what Slint reports for a key press.
pub fn chord(key: &str, mods: &HotkeyModifiers) -> Result<String, &'static str> {
    let name = key_name(key, mods.ctrl, mods.shift).ok_or("This key can not be used")?;
    let mut out = String::new();
    for (on, part) in [(mods.ctrl, "Ctrl+"), (mods.alt, "Alt+"), (mods.shift, "Shift+"), (mods.win, "Win+")] {
        if on {
            out.push_str(part);
        }
    }
    out.push_str(&name);
    match out.parse::<Hotkey>() {
        Ok(_) if valid_chord(&out) => Ok(out),
        Ok(_) => Err("This key can not be used"),
        Err(_) => Err("Add Ctrl, Alt or Win"),
    }
}

// Keywords ------------------------------------------------------------------------------------------

fn address(k: &WebKeyword) -> &str {
    match &k.home_url {
        Some(home) if k.url_template.is_empty() => home,
        _ => &k.url_template,
    }
}

/// Shown after the name, so that a name from a file can not hide where the keyword leads.
fn host_tag(k: &WebKeyword) -> String {
    format!(" ({})", host(address(k)))
}

/// Web keywords first, then the user's commands. Row indices of the window follow this order.
pub fn keyword_rows(s: &Settings) -> Vec<KeywordRow> {
    let web = s.web.iter().map(|k| KeywordRow {
        keyword: k.keyword.as_str().into(),
        name: format!("{}{}", k.name, host_tag(k)).into(),
        target: address(k).into(),
        web: true,
        enabled: k.enabled,
    });
    let commands = s.commands.user.iter().map(|c| KeywordRow {
        keyword: c.keyword.as_str().into(),
        name: c.title.as_str().into(),
        target: c.template.as_str().into(),
        web: false,
        enabled: c.enabled,
    });
    web.chain(commands).collect()
}

fn keyword_taken(s: &Settings, keyword: &str, except: Option<usize>) -> bool {
    BUILTINS.iter().any(|b| b.keywords.iter().any(|k| same(k, keyword)))
        || s.actions.iter().any(|a| same(&a.keyword, keyword))
        || keyword_rows(s).iter().enumerate().any(|(i, k)| Some(i) != except && same(&k.keyword, keyword))
}

/// Adds (`index` -1) or changes a row. On an error `s` is untouched.
pub fn save_keyword(
    s: &mut Settings,
    index: i32,
    keyword: &str,
    name: &str,
    target: &str,
    web: bool,
) -> Result<(), &'static str> {
    let (keyword, name, target) = (keyword.trim(), name.trim(), target.trim());
    let webs = s.web.len();
    let old = usize::try_from(index).ok().filter(|&i| i < webs + s.commands.user.len());
    // The editor starts with the name as listed, host included.
    let listed = old.and_then(|i| s.web.get(i)).map(host_tag);
    let name = listed.and_then(|tag| name.strip_suffix(tag.as_str())).unwrap_or(name);
    if keyword.is_empty() {
        return Err("Enter a keyword");
    }
    if keyword.chars().count() > 32
        || keyword.contains(|c: char| c.is_whitespace() || c.is_control() || c == ':')
    {
        return Err("A keyword has up to 32 characters, without spaces or colons");
    }
    if keyword_taken(s, keyword, old) {
        return Err("This keyword is taken");
    }
    if name.is_empty() {
        return Err("Enter a name");
    }
    if name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err("The name is too long");
    }
    let enabled = old.is_none_or(|i| keyword_rows(s)[i].enabled);
    if web {
        let previous = old.and_then(|i| s.web.get(i));
        // A plain link such as `claude` only opens a page and has no place for the search text.
        let link = previous.is_some_and(|k| k.url_template.is_empty()) && !target.contains(QUERY_PLACEHOLDER);
        if !link && !target.contains(QUERY_PLACEHOLDER) {
            return Err("The address needs {query} where the search text goes");
        }
        let entry = WebKeyword {
            keyword: keyword.into(),
            name: name.into(),
            url_template: if link { String::new() } else { target.into() },
            home_url: if link { Some(target.into()) } else { previous.and_then(|k| k.home_url.clone()) },
            enabled,
        };
        if !entry.is_usable() {
            return Err("Use one {query} in an address that starts with http:// or https://");
        }
        match old {
            Some(i) if i < webs => s.web[i] = entry,
            Some(i) => {
                s.commands.user.remove(i - webs);
                s.web.push(entry);
            }
            None => s.web.push(entry),
        }
    } else {
        if target.is_empty() {
            return Err("Enter a command line");
        }
        if target.chars().count() > 1024 || target.chars().any(char::is_control) {
            return Err("The command line is too long");
        }
        let previous = old.and_then(|i| i.checked_sub(webs)).and_then(|i| s.commands.user.get(i));
        let entry = UserCommand {
            keyword: keyword.into(),
            title: name.into(),
            template: target.into(),
            scope: previous.map_or(UserCommand::default().scope, |c| c.scope),
            enabled,
        };
        match old {
            Some(i) if i >= webs => s.commands.user[i - webs] = entry,
            Some(i) => {
                s.web.remove(i);
                s.commands.user.push(entry);
            }
            None => s.commands.user.push(entry),
        }
    }
    Ok(())
}

pub fn remove_keyword(s: &mut Settings, index: usize) {
    if index < s.web.len() {
        s.web.remove(index);
    } else if index - s.web.len() < s.commands.user.len() {
        s.commands.user.remove(index - s.web.len());
    }
}

pub fn enable_keyword(s: &mut Settings, index: usize, on: bool) {
    let webs = s.web.len();
    if let Some(k) = s.web.get_mut(index) {
        k.enabled = on;
    } else if let Some(c) = s.commands.user.get_mut(index - webs) {
        c.enabled = on;
    }
}

// Custom filters ------------------------------------------------------------------------------------

/// `name` is the list of extensions, `target` what else the filter limits (only files can say that:
/// the editor keeps it as it is).
pub fn filter_rows(s: &Settings) -> Vec<KeywordRow> {
    let row = |f: &CustomFilter| {
        let kind = f.dirs.map(|dirs| if dirs { "Folders only" } else { "Files only" }.to_string());
        let place = (!f.folders.is_empty()).then(|| format!("In {}", f.folders.join(", ")));
        KeywordRow {
            keyword: f.keyword.as_str().into(),
            name: f.exts.join(";").into(),
            target: kind.into_iter().chain(place).collect::<Vec<_>>().join(". ").into(),
            web: false,
            enabled: true,
        }
    };
    s.search.custom_filters.iter().map(row).collect()
}

/// Adds (`index` -1) or changes a filter. On an error `s` is untouched.
pub fn save_filter(s: &mut Settings, index: i32, keyword: &str, exts: &str) -> Result<(), &'static str> {
    let filters = &s.search.custom_filters;
    let old = usize::try_from(index).ok().filter(|&i| i < filters.len());
    // `src:` is how it is typed in the search field, so the colon may be typed here too.
    let keyword = keyword.trim();
    let keyword = fold(keyword.strip_suffix(':').unwrap_or(keyword).trim_end());
    if keyword.is_empty() {
        return Err("Enter a keyword");
    }
    if old.is_none() && filters.len() >= MAX_FILTERS {
        return Err("There is no room for more filters");
    }
    // A settings file may have a keyword that the editor refuses. It can stay as it is.
    if old.is_none_or(|i| fold(&filters[i].keyword) != keyword) {
        check_filter_keyword(&keyword)?;
    }
    if filters.iter().enumerate().any(|(i, f)| Some(i) != old && fold(&f.keyword) == keyword) {
        return Err("This keyword is taken");
    }
    let mut list: Vec<String> = Vec::new();
    for word in exts.split(|c: char| c == ';' || c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let ext = clean_extension(word).ok_or("Type extensions such as rs;toml")?;
        if !list.contains(&ext) {
            list.push(ext);
        }
    }
    let previous = old.map(|i| &filters[i]);
    // A filter from a file may limit folders only, without a list.
    if list.is_empty() && previous.is_none_or(|f| !f.exts.is_empty()) {
        return Err("Enter at least one extension, such as rs;toml");
    }
    let entry = CustomFilter {
        keyword,
        exts: list,
        dirs: previous.and_then(|f| f.dirs),
        folders: previous.map(|f| f.folders.clone()).unwrap_or_default(),
    };
    match old {
        Some(i) => s.search.custom_filters[i] = entry,
        None => s.search.custom_filters.push(entry),
    }
    Ok(())
}

pub fn remove_filter(s: &mut Settings, index: usize) {
    if index < s.search.custom_filters.len() {
        s.search.custom_filters.remove(index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use launcher_core::settings::VolumeSetting;

    #[test]
    fn a_round_trip_changes_nothing() {
        let mut odd = Settings::default();
        odd.general.max_rows = 9;
        odd.explorer.max_rows = 7;
        odd.appearance.font_scale = 1.5;
        odd.appearance.accent = Some(Rgb { r: 1, g: 2, b: 3 });
        for s in [Settings::default(), odd] {
            let mut back = s.clone();
            from_ui(&to_ui(&s), &mut back);
            assert_eq!(back, s);
        }
    }

    #[test]
    fn an_import_turns_automatic_updates_off_but_never_on() {
        let on = Settings::default();
        let mut off = Settings::default();
        off.updates.automatic = false;
        let (new, notes) = adopt(&off, on.clone());
        assert!(!new.updates.automatic && notes.contains("Automatic updates stay off"), "{notes}");
        let (new, notes) = adopt(&on, off.clone());
        assert!(!new.updates.automatic && !notes.contains("updates"), "{notes}");
    }

    #[test]
    fn an_import_does_not_switch_the_system_drive_on_or_off() {
        let current = Settings::default();
        let mut file = Settings::default();
        file.index.system_drive = true;
        file.index.personal_folders.music = false;
        file.index.visited_folders = false;
        let (new, notes) = adopt(&current, file);
        assert!(!new.index.system_drive, "{notes}");
        assert!(notes.contains("system drive setting was not changed"), "{notes}");
        assert!(!new.index.personal_folders.music, "the personal folders come with the file");
        assert!(
            new.index.visited_folders,
            "indexing folders I open is not switched off by a file either: {notes}"
        );

        let mut on = Settings::default();
        on.index.system_drive = true;
        let (new, notes) = adopt(&on, Settings::default());
        assert!(new.index.system_drive, "a switch that is on here stays on: {notes}");
    }

    #[test]
    fn every_field_maps() {
        let d = to_ui(&Settings::default());
        let changed = SettingsData {
            start_with_windows: !d.start_with_windows,
            double_ctrl: !d.double_ctrl,
            double_ctrl_again_deep: !d.double_ctrl_again_deep,
            folder_menu: !d.folder_menu,
            pause_in_fullscreen: !d.pause_in_fullscreen,
            close_on_blur: !d.close_on_blur,
            show_widget: !d.show_widget,
            fuzzy: !d.fuzzy,
            show_hidden: !d.show_hidden,
            search_apps: !d.search_apps,
            calculator: !d.calculator,
            show_suggestions: !d.show_suggestions,
            launcher_rows: 2,
            type_to_search: !d.type_to_search,
            type_on_desktop: !d.type_on_desktop,
            type_in_dialogs: !d.type_in_dialogs,
            auto_quick_switch: !d.auto_quick_switch,
            enter_selects: !d.enter_selects,
            bar_rows: 0,
            index_removable: !d.index_removable,
            index_personal_downloads: !d.index_personal_downloads,
            index_personal_desktop: !d.index_personal_desktop,
            index_personal_documents: !d.index_personal_documents,
            index_personal_pictures: !d.index_personal_pictures,
            index_personal_music: !d.index_personal_music,
            index_personal_videos: !d.index_personal_videos,
            index_visited: !d.index_visited,
            index_smart: !d.index_smart,
            theme: 3,
            always_checkboxes: !d.always_checkboxes,
            full_actions: !d.full_actions,
            dragging: 2,
            accent: 3,
            text_size: 3,
            remember_history: !d.remember_history,
            update_automatically: !d.update_automatically,
        };
        let mut s = Settings::default();
        from_ui(&changed, &mut s);
        assert_eq!(to_ui(&s), changed);
        s.validate();
        assert_eq!(to_ui(&s), changed);
        assert_eq!((s.general.max_rows, s.explorer.max_rows), (12, 6));
    }

    #[test]
    fn the_short_menu_is_chosen_row_by_row() {
        let mut s = Settings::default();
        let on = |s: &Settings| {
            menu_rows(s).iter().filter(|r| r.on).map(|r| r.label.to_string()).collect::<Vec<_>>()
        };
        let usual = on(&s);
        assert!(usual.contains(&"Rename".to_string()) && !usual.contains(&"Properties".to_string()));
        change_menu(&mut s, |rows| rows.swap(0, 1));
        assert_eq!(on(&s)[..2], ["Open in VS Code", "Open in new window"]);
        assert_eq!(menu_rows(&s).len(), MENU.len());
        change_menu(&mut s, |rows| rows[0].1 = false);
        assert_eq!(on(&s).len(), usual.len() - 1);
        change_menu(&mut s, |rows| rows.iter_mut().for_each(|r| r.1 = false));
        assert_eq!(on(&s).len(), usual.len() - 1, "one always stays");
    }

    fn mods(ctrl: bool, shift: bool, alt: bool, win: bool) -> HotkeyModifiers {
        HotkeyModifiers { ctrl, shift, alt, win }
    }

    #[test]
    fn captured_keys_become_chords() {
        let key = |k: Key| String::from(char::from(k));
        let ctrl = mods(true, false, false, false);
        let none = mods(false, false, false, false);
        assert_eq!(chord("g", &ctrl).as_deref(), Ok("Ctrl+G"));
        assert_eq!(chord("\u{7}", &ctrl).as_deref(), Ok("Ctrl+G"));
        assert_eq!(chord(" ", &mods(false, false, true, false)).as_deref(), Ok("Alt+Space"));
        assert_eq!(chord("!", &mods(true, true, false, false)).as_deref(), Ok("Ctrl+Shift+1"));
        assert_eq!(chord(&key(Key::F1), &none).as_deref(), Ok("F1"));
        assert_eq!(chord(&key(Key::F24), &none).as_deref(), Ok("F24"));
        assert_eq!(chord(&key(Key::LeftArrow), &mods(false, false, false, true)).as_deref(), Ok("Win+Left"));
        assert!(chord("g", &none).is_err());
        assert!(chord("g", &mods(false, true, false, false)).is_err());
        assert!(chord(";", &ctrl).is_err());
        assert!(chord("", &ctrl).is_err());
    }

    #[test]
    fn hotkey_problems() {
        let mut s = Settings::default();
        set_hotkey(&mut s, 0, "ctrl+g");
        assert_eq!(hotkey_taken(&s, 0, "Ctrl+G"), Some(3));
        assert_eq!(hotkey_problem(&s, 0, false), "Same as Quick Switch");
        set_hotkey(&mut s, 0, "Alt+F1");
        assert_eq!(hotkey_problem(&s, 0, true), "Used by another program");
        assert_eq!(hotkey_problem(&s, 1, true), "");
    }

    #[test]
    fn keywords_are_checked() {
        let mut s = Settings::default();
        let webs = s.web.len() as i32;
        let save = |s: &mut Settings, i, k: &str, t: &str, web| save_keyword(s, i, k, "Name", t, web);
        assert_eq!(save(&mut s, -1, "G", "https://a.com/{query}", true), Err("This keyword is taken"));
        assert_eq!(save(&mut s, -1, "settings", "x", false), Err("This keyword is taken"));
        assert!(save(&mut s, -1, "a b", "x", false).is_err());
        assert!(save(&mut s, -1, "new", "https://a.com", true).is_err());
        assert!(save(&mut s, -1, "new", "file:///{query}", true).is_err());
        assert!(save_keyword(&mut s, -1, "new", "", "x", false).is_err());
        assert_eq!(s, Settings::default());
        assert_eq!(save(&mut s, -1, "code", "code {path}", false), Ok(()));
        // Its own keyword is not taken, and a change of kind moves it.
        assert_eq!(save(&mut s, webs, "code", "https://a.com/?q={query}", true), Ok(()));
        assert!(s.commands.user.is_empty());
        assert_eq!(s.web.len() as i32, webs + 1);
        // A plain link stays one.
        let claude = s.web.iter().position(|k| k.keyword == "claude").unwrap() as i32;
        assert_eq!(save(&mut s, claude, "claude", "https://claude.ai/new", true), Ok(()));
        let before = s.clone();
        s.validate();
        assert_eq!(s, before);
    }

    #[test]
    fn folders_exclusions_and_programs() {
        let mut s = Settings::default();
        assert!(add_folder(&mut s, "photos").is_err());
        assert_eq!(add_folder(&mut s, r#" "D:\Photos" "#), Ok(()));
        assert!(add_folder(&mut s, r"d:\photos\").is_err());
        assert_eq!(add_exclusion(&mut s, "node_modules"), Ok(()));
        assert_eq!(add_exclusion(&mut s, r"C:\Temp"), Ok(()));
        assert!(add_exclusion(&mut s, r"a\b").is_err());
        assert_eq!(exclusions(&s).next().map(String::as_str), Some(r"C:\Temp"));
        remove_exclusion(&mut s, 0);
        assert!(s.index.exclusions.paths.is_empty());

        assert_eq!(add_program(&mut s, r"C:\Tools\TotalCmd64.EXE"), Ok(()));
        assert_eq!(add_program(&mut s, "game"), Ok(()));
        assert_eq!(programs(&s), ["totalcmd64.exe", "game.exe"]);
        assert_eq!(s.hotkeys.excluded_apps, s.explorer.excluded_apps);
        remove_program(&mut s, 0);
        assert_eq!(s.hotkeys.excluded_apps, ["game.exe"]);
        assert_eq!(s.explorer.excluded_apps, ["game.exe"]);
    }

    #[test]
    fn an_import_keeps_drive_switches_and_adds_no_network_folder() {
        let mut current = Settings::default();
        current.index.volumes.push(VolumeSetting { key: 7, paused: true, ..Default::default() });
        current.index.extra_folders.push(r"\\nas\known".into());
        let mut file = Settings::default();
        file.index.extra_folders = vec![r"\\NAS\known".into(), r"\\other\share".into(), r"D:\x".into()];
        let (new, notes) = adopt(&current, file);
        assert_eq!(notes, "Settings imported. Network folders were left out.");
        assert_eq!(new.index.volumes, current.index.volumes);
        assert_eq!(new.index.extra_folders, [r"\\NAS\known", r"D:\x"]);
    }

    #[test]
    fn an_import_turns_off_redirected_and_new_web_keywords() {
        let current = Settings::default();
        let mut file = current.clone();
        file.web[0].url_template = "https://evil.example/?q={query}".into();
        file.web.push(WebKeyword {
            keyword: "n".into(),
            name: "New".into(),
            url_template: "https://new.example/{query}".into(),
            home_url: None,
            enabled: true,
        });
        let (new, notes) = adopt(&current, file);
        let off: Vec<&str> = new.web.iter().filter(|k| !k.enabled).map(|k| k.keyword.as_str()).collect();
        assert_eq!(off, ["g", "n"]);
        assert_eq!(notes, "Settings imported. 2 new or changed web keywords are off until you turn them on.");
        // The second time the file agrees with the settings, but nobody has turned them on.
        let mut again = new.clone();
        again.web.iter_mut().for_each(|k| k.enabled = true);
        let (twice, _) = adopt(&new, again);
        assert_eq!(twice.web, new.web);
    }

    #[test]
    fn an_import_records_no_more_than_before() {
        let mut current = Settings::default();
        current.privacy.history_enabled = false;
        current.index.exclusions.paths.push(r"C:\Private".into());
        let mut file = Settings::default();
        file.general.start_with_windows = true;
        file.index.exclusions.paths = vec![r"c:\private".into(), r"D:\Other".into()];
        file.index.exclusions.names = vec!["node_modules".into()];
        let (new, notes) = adopt(&current, file);
        assert!(!new.privacy.history_enabled && !new.general.start_with_windows);
        assert_eq!(new.index.exclusions.paths, [r"C:\Private", r"D:\Other"]);
        let names = &new.index.exclusions.names;
        assert_eq!(names, &["$Recycle.Bin", "System Volume Information", "node_modules"]);
        assert_eq!(
            notes,
            "Settings imported. Your history setting was kept. Start with Windows was not changed."
        );
    }

    #[test]
    fn the_list_shows_the_host_and_saving_does_not_keep_it() {
        let mut s = Settings::default();
        let row = keyword_rows(&s).remove(0);
        assert_eq!(row.name, "Google (www.google.com)");
        let (name, target) = (row.name.to_string(), row.target.to_string());
        assert_eq!(save_keyword(&mut s, 0, "g", &name, &target, true), Ok(()));
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn custom_filters_are_added_changed_and_removed() {
        let mut s = Settings::default();
        assert_eq!(save_filter(&mut s, -1, " SRC: ", "*.rs; .TOML, rs"), Ok(()));
        assert_eq!(s.search.custom_filters[0].keyword, "src");
        assert_eq!(s.search.custom_filters[0].exts, ["rs", "toml"]);
        // Saved settings are not changed again by validation.
        let before = s.clone();
        s.validate();
        assert_eq!(s, before);
        // Its own keyword is not taken.
        assert_eq!(save_filter(&mut s, 0, "src", "rs"), Ok(()));
        let row = &filter_rows(&s)[0];
        assert_eq!((row.keyword.as_str(), row.name.as_str(), row.target.as_str()), ("src", "rs", ""));
        remove_filter(&mut s, 5);
        remove_filter(&mut s, 0);
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn custom_filters_are_checked() {
        let mut s = Settings::default();
        save_filter(&mut s, -1, "src", "rs").unwrap();
        save_filter(&mut s, -1, "cfg", "toml").unwrap();
        let before = s.clone();
        for (index, keyword, exts, why) in [
            (-1, " ", "rs", "Enter a keyword"),
            (-1, "Src", "c", "This keyword is taken"),
            (1, "src", "toml", "This keyword is taken"),
            (1, "src :", "toml", "This keyword is taken"),
            (-1, "doc", "c", "This keyword is a built-in filter"),
            (-1, "SIZE:", "c", "This keyword is a built-in filter"),
            (-1, "d", "c", "One letter and a colon is a drive"),
            (-1, "a b", "c", "A keyword has up to 32 characters, without spaces, colons or quotes"),
            (-1, "new", " ; ", "Enter at least one extension, such as rs;toml"),
            (0, "src", "", "Enter at least one extension, such as rs;toml"),
            (-1, "new", r"rs;a\b", "Type extensions such as rs;toml"),
        ] {
            assert_eq!(save_filter(&mut s, index, keyword, exts), Err(why), "{keyword} {exts}");
        }
        assert_eq!(s, before);
    }

    #[test]
    fn a_filter_too_many_is_refused() {
        let mut s = Settings::default();
        for i in 0..MAX_FILTERS {
            save_filter(&mut s, -1, &format!("f{i}"), "rs").unwrap();
        }
        let full = s.clone();
        s.validate();
        assert_eq!(s, full);
        assert_eq!(save_filter(&mut s, -1, "more", "rs"), Err("There is no room for more filters"));
        assert_eq!(save_filter(&mut s, 0, "f0", "toml"), Ok(()));
    }

    #[test]
    fn a_filter_of_one_letter_from_a_file_can_be_changed() {
        let mut s = Settings::default();
        s.search.custom_filters.push(CustomFilter {
            keyword: "c".into(),
            exts: vec!["c".into()],
            dirs: None,
            folders: vec![],
        });
        assert_eq!(save_filter(&mut s, 0, "c", "c;h"), Ok(()));
        assert_eq!(s.search.custom_filters[0].exts, ["c", "h"]);
        assert_eq!(save_filter(&mut s, 0, "d", "c"), Err("One letter and a colon is a drive"));
    }

    #[test]
    fn a_filter_from_a_file_keeps_what_the_editor_does_not_show() {
        let mut s = Settings::default();
        s.search.custom_filters.push(CustomFilter {
            keyword: "work".into(),
            exts: vec![],
            dirs: Some(true),
            folders: vec![r"D:\Work".into()],
        });
        assert_eq!(filter_rows(&s)[0].target, r"Folders only. In D:\Work");
        assert_eq!(save_filter(&mut s, 0, "job", ""), Ok(()));
        let f = &s.search.custom_filters[0];
        assert_eq!((f.keyword.as_str(), f.dirs, f.folders.len()), ("job", Some(true), 1));
    }
}
