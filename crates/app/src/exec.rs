//! What can be done with a result, and doing it. Everything that touches the shell runs on worker
//! threads; paths are passed as typed values, never through a command line built from text.
use launcher_core::commands::CommandId;
use launcher_core::settings::{ActionScope, CustomAction as StoredAction};
use std::path::{Path, PathBuf};
use windows_platform::events::{TypeHost, TypeTarget};
use windows_platform::explorer::ExplorerError;
use windows_platform::shell::actions::{self, Action, Outcome, Target};
use windows_platform::shell::apps;
use windows_platform::shell::cmdline::preview_command_line;
use windows_platform::shell::cmdline::{CustomAction, CustomContext};
use windows_platform::shell::commands::{self as system, SystemProgram};
use windows_platform::shell::editor;

use crate::core::Core;
use crate::item::{Item, Kind};
use crate::places;
use crate::{ActionItem, IconName};

/// Where an action was started from.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// The Explorer window or dialog the bar belongs to; results open in place there.
    pub host: Option<TypeTarget>,
    pub folder: Option<String>,
    pub query: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Default,
    /// Show the item in its folder.
    Reveal,
    Admin,
}

pub type Result = std::result::Result<(), String>;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn entry(id: &str, label: &str, icon: IconName, shortcut: &str) -> ActionItem {
    ActionItem {
        id: id.into(),
        label: label.into(),
        icon,
        shortcut: shortcut.into(),
        divider: false,
        danger: false,
    }
}

fn elevatable(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        ["exe", "msi", "bat", "cmd", "lnk", "msc", "ps1"].iter().any(|x| e.eq_ignore_ascii_case(x))
    })
}

/// Whether a code editor is of any use for this file: not for programs, media and Office documents.
fn is_text(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()).map(str::to_lowercase) else { return true };
    let ext = ext.as_str();
    const OTHER: [&str; 12] =
        ["zip", "7z", "rar", "gz", "iso", "dll", "sys", "bin", "dat", "db", "idx", "woff2"];
    const DOCUMENTS: [&str; 5] = ["txt", "md", "csv", "log", "tex"];
    use search_core::kinds;
    let text = DOCUMENTS.contains(&ext) || matches!(ext, "svg" | "bat" | "cmd");
    let lists = [kinds::DOC, kinds::PIC, kinds::VIDEO, kinds::AUDIO, kinds::APP];
    text || !(OTHER.contains(&ext) || lists.iter().any(|l| l.contains(&ext)))
}

/// The actions of a result, the default one first.
pub fn choices(core: &Core, item: &Item, context: &Context) -> Vec<ActionItem> {
    use IconName as I;
    let own_section = item.section == places::FAVORITES;
    let star = if core.is_favorite(item) { "Remove from favorites" } else { "Add to favorites" };
    let mut out = Vec::new();
    // Favorites are in the order of the user, so they can be moved.
    let favorite = |out: &mut Vec<ActionItem>, divider| {
        out.push(ActionItem { divider, ..entry("favorite", star, I::Star, "Ctrl+D") });
        if own_section {
            out.push(entry("move-up", "Move up", I::ChevronUp, "Alt+↑"));
            out.push(entry("move-down", "Move down", I::ChevronDown, "Alt+↓"));
        }
    };
    let place = context.host.map(|h| h.host);
    let open = match (place, item.is_dir()) {
        (Some(TypeHost::FileDialog), false) => "Choose in the dialog",
        (Some(TypeHost::Explorer | TypeHost::FileDialog), true) if item.is_drive() => "Go to this drive",
        (Some(TypeHost::Explorer | TypeHost::FileDialog), true) => "Go to this folder",
        _ => "Open",
    };
    match &item.kind {
        Kind::Path { .. } if item.is_drive() => {
            out.push(entry("open", open, I::Open, "Enter"));
            out.push(entry("scope", "Search in this drive", I::Search, "Tab"));
            out.push(entry("inside", "What is in here", I::Chart, ""));
            out.push(entry("copies", "Find duplicates", I::Copy, ""));
            out.push(entry("new-window", "Open in new window", I::Plus, "Ctrl+Enter"));
            if editor::vs_code().is_some() {
                out.push(entry("vs-code", "Open in VS Code", I::App, ""));
            }
            out.push(entry("terminal", "Open terminal here", I::Terminal, "Ctrl+T"));
            out.push(ActionItem { divider: true, ..entry("copy-path", "Copy path", I::Copy, "") });
            own_actions(core, true, &mut out);
            out.push(entry("properties", "Properties", I::Info, ""));
            out.push(entry("menu", "Windows menu", I::Plus, ""));
        }
        Kind::Path { path, is_dir, .. } => {
            out.push(entry("open", open, I::Open, "Enter"));
            if *is_dir {
                out.push(entry("new-window", "Open in new window", I::Plus, "Ctrl+Enter"));
            }
            if (*is_dir || is_text(path)) && editor::vs_code().is_some() {
                out.push(entry("vs-code", "Open in VS Code", I::App, ""));
            }
            out.push(entry("terminal", "Open terminal here", I::Terminal, "Ctrl+T"));
            out.push(entry("reveal", "Show in folder", I::Folder, "Shift+Enter"));
            if *is_dir {
                out.push(entry("scope", "Search in this folder", I::Search, "Tab"));
                out.push(entry("gather", "Bring files here…", I::Basket, ""));
                out.push(entry("inside", "What is in here", I::Chart, ""));
                out.push(entry("copies", "Find duplicates", I::Copy, ""));
            } else {
                out.push(entry("open-with", "Open with", I::App, ""));
            }
            if elevatable(path) {
                out.push(entry("admin", "Run as administrator", I::Shield, "Ctrl+Shift+Enter"));
            }
            let mut copy = entry("copy-path", "Copy path", I::Copy, "Ctrl+Shift+C");
            copy.divider = true;
            out.push(copy);
            out.push(entry("copy-name", "Copy name", I::Copy, ""));
            out.push(entry("copy", if *is_dir { "Copy folder" } else { "Copy file" }, I::Copy, "Ctrl+C"));
            out.push(entry("cut", if *is_dir { "Cut folder" } else { "Cut file" }, I::Cut, "Ctrl+X"));
            favorite(&mut out, true);
            own_actions(core, *is_dir, &mut out);
            out.push(entry("properties", "Properties", I::Info, ""));
            out.push(entry("menu", "Windows menu", I::Plus, ""));
            let mut rename = entry("rename", "Rename", I::Grip, "F2");
            rename.divider = true;
            out.push(rename);
            let mut delete = entry("recycle", "Move to Recycle Bin", I::Trash, "");
            delete.danger = true;
            out.push(delete);
        }
        Kind::App(app) => {
            out.push(entry("open", "Open", I::Open, "Enter"));
            out.push(entry("admin", "Run as administrator", I::Shield, "Ctrl+Shift+Enter"));
            if app.target.is_some() || app.path.is_some() {
                out.push(entry("reveal", "Show in folder", I::Folder, "Shift+Enter"));
            }
            favorite(&mut out, false);
        }
        Kind::Web { .. } => {
            out.push(entry("open", "Open in browser", I::Globe, "Enter"));
            out.push(entry("copy-path", "Copy address", I::Copy, ""));
        }
        Kind::Calc { .. } => out.push(entry("open", "Copy result", I::Copy, "Enter")),
        Kind::Builtin { .. } | Kind::User { .. } => out.push(entry("open", "Run", I::Terminal, "Enter")),
        Kind::Add(_) => out.push(entry("open", star, I::Star, "Enter")),
        Kind::Act { folder, .. } => return choices(core, folder, context),
        Kind::Prompt => {}
    }
    out
}

/// Those made by the user.
fn own_actions(core: &Core, is_dir: bool, out: &mut Vec<ActionItem>) {
    for (i, a) in core.settings().actions.iter().enumerate() {
        let fits = match a.scope {
            ActionScope::Any => true,
            ActionScope::Files => !is_dir,
            ActionScope::Folders => is_dir,
        };
        if a.enabled && fits {
            out.push(entry(&format!("custom:{i}"), &a.title, IconName::Terminal, ""));
        }
    }
}

/// What the short menu of a file or folder can have beside "Open", with the names on the settings page,
/// and whether it is there without a choice of the user.
pub const MENU: [(&str, &str, bool); 20] = [
    ("new-window", "Open in new window", true),
    ("vs-code", "Open in VS Code", true),
    ("terminal", "Open terminal here", true),
    ("reveal", "Show in folder", true),
    ("scope", "Search in this folder", false),
    ("gather", "Bring files here…", true),
    ("inside", "What is in here", true),
    ("copies", "Find duplicates", true),
    ("open-with", "Open with", true),
    ("admin", "Run as administrator", true),
    ("copy-path", "Copy path", true),
    ("copy-name", "Copy name", false),
    ("copy", "Copy", true),
    ("cut", "Cut", true),
    ("favorite", "Add to favorites", false),
    ("custom", "Your own actions", true),
    ("properties", "Properties", false),
    ("menu", "Windows menu", false),
    ("rename", "Rename", true),
    ("recycle", "Move to Recycle Bin", true),
];

/// The ones that the user chose, in their order, after "Open". "More…" has the rest.
fn chosen_ones(all: Vec<ActionItem>, chosen: &[String]) -> Vec<ActionItem> {
    let place = |a: &ActionItem| {
        let id = a.id.as_str();
        let id = if id.starts_with("custom:") { "custom" } else { id };
        if id == "open" {
            Some(0)
        } else {
            chosen.iter().position(|c| c == id).map(|i| i + 1)
        }
    };
    let count = all.len();
    let mut out: Vec<ActionItem> =
        all.into_iter().filter(|a| place(a).is_some()).map(|a| ActionItem { divider: false, ..a }).collect();
    out.sort_by_key(place);
    if out.len() < count {
        out.push(ActionItem { divider: true, ..entry("more", "More…", IconName::ChevronRight, "") });
    }
    out
}

/// The actions that are needed most, or those that the user `chosen`, and "More…" for the rest.
pub fn main_ones(all: Vec<ActionItem>, is_dir: bool, chosen: &[String]) -> Vec<ActionItem> {
    if !chosen.is_empty() {
        return chosen_ones(all, chosen);
    }
    let main = |id: &str| match id {
        "open" | "vs-code" | "copy" | "cut" | "rename" | "recycle" => true,
        "new-window" | "terminal" | "gather" | "inside" | "copies" => is_dir,
        "reveal" | "open-with" | "admin" | "copy-path" => !is_dir,
        // Made by the user.
        _ => id.starts_with("custom:"),
    };
    if all.iter().filter(|a| !main(&a.id)).count() < 3 {
        return all;
    }
    short(all, main, is_dir)
}

/// The same for the folder the user is in: opening it, searching in it or deleting it is not what it is
/// asked for.
pub fn here_ones(all: Vec<ActionItem>) -> Vec<ActionItem> {
    let main = |id: &str| match id {
        "new-window" | "vs-code" | "terminal" | "gather" | "copy-path" | "properties" => true,
        _ => id.starts_with("custom:"),
    };
    short(all, main, false)
}

fn short(all: Vec<ActionItem>, main: impl Fn(&str) -> bool, is_dir: bool) -> Vec<ActionItem> {
    let mut out: Vec<ActionItem> = all.into_iter().filter(|a| main(&a.id)).collect();
    // The first of its group, now that "Copy path" is not there.
    if let Some(copy) = out.iter_mut().find(|a| is_dir && a.id == "copy") {
        copy.divider = true;
    }
    out.push(ActionItem { divider: true, ..entry("more", "More…", IconName::ChevronRight, "") });
    out
}

/// "Cancel" comes first, so that a second Enter by accident does nothing.
pub fn confirmation(label: &str, icon: IconName) -> Vec<ActionItem> {
    let mut go = entry("confirm", label, icon, "");
    go.danger = true;
    vec![entry("cancel", "Cancel", IconName::Close, "Esc"), go]
}

/// Question and button for items that must not run on a single Enter.
pub fn needs_confirmation(item: &Item) -> Option<(&'static str, &'static str)> {
    match &item.kind {
        Kind::Builtin { id: CommandId::Shutdown, .. } => Some(("Shut down this PC?", "Shut down")),
        Kind::Builtin { id: CommandId::Restart, .. } => Some(("Restart this PC?", "Restart")),
        Kind::Builtin { id: CommandId::Signout, .. } => Some(("Sign out of Windows?", "Sign out")),
        _ => None,
    }
}

fn run(action: Action, target: &Target) -> std::result::Result<Outcome, String> {
    actions::execute(&action, std::slice::from_ref(target), 0).map_err(text)
}

/// Opens a result. Blocks: worker threads only.
pub fn open(core: &Core, item: &Item, context: &Context, how: Open) -> Result {
    match &item.kind {
        Kind::Path { path, is_dir, .. } => open_path(core, path, *is_dir, context, how),
        Kind::App(app) => match how {
            Open::Default => apps::launch(app).map_err(text),
            Open::Admin => apps::launch_as_admin(app).map_err(text),
            Open::Reveal => {
                let file = app.path.clone().or(app.target.clone());
                let file = file.ok_or("Windows does not say where this app is")?;
                core.explorer.reveal(&file).map_err(text)
            }
        },
        Kind::Web { url } => system::open_url(url).map_err(text),
        Kind::Calc { copy } => actions::copy_text(copy, 0).map_err(text),
        Kind::User { command, argument } => {
            let (program, args) = split_program(&command.template);
            let action = CustomAction {
                title: command.title.clone(),
                program,
                args_template: args,
                working_dir: context.folder.clone(),
                run_as_admin: false,
                hidden: false,
            };
            custom(action, &[], context, argument.clone().unwrap_or_default())
        }
        Kind::Builtin { id, argument } => builtin(core, *id, argument.as_deref(), context),
        // The app does these itself.
        Kind::Add(_) | Kind::Act { .. } | Kind::Prompt => Ok(()),
    }
}

/// Whether the window did nothing and a new one may open instead. After a timeout it still gets there,
/// and the user would have two.
fn did_nothing(e: ExplorerError) -> bool {
    match e {
        ExplorerError::NotStarted
        | ExplorerError::NotFound
        | ExplorerError::Unsupported
        | ExplorerError::Os(_) => true,
        ExplorerError::Timeout => false,
    }
}

fn open_path(core: &Core, path: &Path, is_dir: bool, context: &Context, how: Open) -> Result {
    let target = Target::new(path, is_dir);
    // Explorer is told by name, so names that are not valid Unicode take the general way.
    let name = path.to_str();
    match (context.host, name, how) {
        (Some(h), Some(name), Open::Default | Open::Reveal) if h.host == TypeHost::FileDialog => {
            if !is_dir || how == Open::Reveal {
                return core.explorer.pick_file(h.top, name).map_err(text);
            }
            match core.explorer.navigate_dialog(h.top, name) {
                // For example closed in the meantime. A dialog that did not follow is reported.
                Err(e) if did_nothing(e) => run(Action::Open, &target).map(|_| ()),
                done => done.map_err(text),
            }
        }
        (Some(h), Some(name), Open::Default) if h.host == TypeHost::Explorer && is_dir => {
            match core.explorer.navigate(h.top, name) {
                Err(e) if did_nothing(e) => run(Action::Open, &target).map(|_| ()),
                _ => Ok(()),
            }
        }
        (Some(h), Some(name), Open::Reveal) if h.host == TypeHost::Explorer => {
            match core.explorer.select(h.top, name) {
                Err(e) if did_nothing(e) => run(Action::Reveal, &target).map(|_| ()),
                _ => Ok(()),
            }
        }
        (_, Some(name), Open::Reveal) => match core.explorer.reveal(name) {
            Err(e) if did_nothing(e) => run(Action::Reveal, &target).map(|_| ()),
            _ => Ok(()),
        },
        (_, None, Open::Reveal) => run(Action::Reveal, &target).map(|_| ()),
        (_, _, Open::Admin) => run(Action::OpenAsAdmin, &target).map(|_| ()),
        (_, _, Open::Default) => run(Action::Open, &target).map(|_| ()),
    }
}

/// `"C:\My Tools\x.exe" -a {query}` gives the program and the rest.
fn split_program(template: &str) -> (String, String) {
    let t = template.trim();
    if let Some(rest) = t.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
        }
    }
    match t.find(char::is_whitespace) {
        Some(i) => (t[..i].to_string(), t[i..].trim().to_string()),
        None => (t.to_string(), String::new()),
    }
}

fn custom(action: CustomAction, targets: &[Target], context: &Context, query: String) -> Result {
    let context = custom_context(context, query);
    actions::execute(&Action::RunCustom { action, context }, targets, 0).map(|_| ()).map_err(text)
}

fn from_stored(stored: &StoredAction) -> CustomAction {
    CustomAction {
        title: stored.title.clone(),
        program: stored.program.clone(),
        args_template: stored.args.clone(),
        working_dir: None,
        run_as_admin: stored.admin,
        hidden: stored.hidden,
    }
}

fn custom_context(context: &Context, query: String) -> CustomContext {
    CustomContext { query, current_folder: context.folder.as_ref().map(PathBuf::from) }
}

pub fn run_custom(stored: &StoredAction, item: &Item, context: &Context) -> Result {
    custom(from_stored(stored), item.target().as_slice(), context, context.query.clone())
}

/// What `run_custom` would start, for a question to the user.
pub fn command_line(
    stored: &StoredAction,
    item: &Item,
    context: &Context,
) -> std::result::Result<String, String> {
    let paths: Vec<PathBuf> = item.path().cloned().into_iter().collect();
    preview_command_line(&from_stored(stored), &paths, &custom_context(context, context.query.clone()))
}

/// The shell action behind an entry of `choices`.
pub fn shell_action(id: &str) -> Option<Action> {
    Some(match id {
        "open-with" => Action::OpenWith,
        "copy-path" => Action::CopyPath,
        "copy-name" => Action::CopyName,
        "copy" => Action::CopyFiles,
        "cut" => Action::CutFiles,
        "recycle" => Action::Recycle,
        "properties" => Action::Properties,
        "terminal" => Action::OpenTerminal,
        "new-window" => Action::OpenNewWindow,
        "vs-code" => Action::OpenIn { program: editor::vs_code()? },
        _ => return None,
    })
}

/// Commands without a window of our own; the app handles the others before it gets here.
/// Commands that `App::own_command` carries out.
pub fn is_own(id: CommandId) -> bool {
    use CommandId::*;
    matches!(id, Options | RebuildIndex | PauseResumeIndexing | Exit)
}

fn builtin(core: &Core, id: CommandId, argument: Option<&str>, context: &Context) -> Result {
    let folder = context.folder.as_deref();
    let dir = folder.map(Path::new);
    match id {
        CommandId::ParentFolder => {
            let folder = folder.ok_or("No folder is open")?;
            let parent = Path::new(folder).parent().ok_or("This is the top folder")?.to_path_buf();
            open_path(core, &parent, true, context, Open::Default)
        }
        CommandId::Mkdir | CommandId::Touch => {
            let folder = folder.ok_or("No folder is open")?;
            let name = argument.ok_or("Type a name after the command")?.to_string();
            let action =
                if id == CommandId::Mkdir { Action::NewFolder { name } } else { Action::NewFile { name } };
            let made = run(action, &Target::new(folder, true))?;
            if let (Outcome::Created(paths), Some(h)) = (made, context.host) {
                if let Some(path) = paths.first().and_then(|p| p.to_str()) {
                    // The file is there either way; a window that does not follow is no failure.
                    let _ = core.explorer.select(h.top, path);
                }
            }
            Ok(())
        }
        CommandId::Cmd => system::start(SystemProgram::Cmd, dir, false).map_err(text),
        CommandId::CmdAdmin => system::start(SystemProgram::Cmd, dir, true).map_err(text),
        CommandId::PowerShell => system::start(SystemProgram::PowerShell, dir, false).map_err(text),
        CommandId::PowerShellAdmin => system::start(SystemProgram::PowerShell, dir, true).map_err(text),
        CommandId::Terminal => {
            let home = std::env::var("USERPROFILE").unwrap_or_else(|_| r"C:\".into());
            run(Action::OpenTerminal, &Target::new(folder.unwrap_or(&home), true)).map(|_| ())
        }
        CommandId::Lock => system::lock().map_err(text),
        CommandId::Sleep => system::sleep().map_err(text),
        CommandId::Shutdown => system::shutdown().map_err(text),
        CommandId::Restart => system::restart().map_err(text),
        CommandId::Signout => system::sign_out().map_err(text),
        CommandId::Uninstall => system::open_settings("appsfeatures").map_err(text),
        CommandId::Connections => system::open_control_panel("Network Connections").map_err(text),
        CommandId::Hosts => system::start(SystemProgram::Hosts, None, true).map_err(text),
        CommandId::TaskManager => system::start(SystemProgram::TaskManager, None, false).map_err(text),
        CommandId::Control => system::open_control_panel("Control Panel").map_err(text),
        CommandId::EnvVariables => system::start(SystemProgram::Environment, None, false).map_err(text),
        CommandId::EmptyBin => system::empty_recycle_bin(0).map_err(text),
        CommandId::ToggleHidden => system::toggle_hidden_files().map(|_| ()).map_err(text),
        CommandId::ToggleExtensions => system::toggle_extensions().map(|_| ()).map_err(text),
        CommandId::ReloadApps => {
            core.reload_apps();
            Ok(())
        }
        CommandId::Options | CommandId::RebuildIndex | CommandId::PauseResumeIndexing | CommandId::Exit => {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_short_menu_has_the_main_actions_and_the_way_to_the_rest() {
        let menu = |ids: &[&str], is_dir| {
            let all = ids.iter().map(|id| entry(id, id, IconName::None, "")).collect();
            main_ones(all, is_dir, &[]).iter().map(|a| a.id.to_string()).collect::<Vec<_>>().join(" ")
        };
        let folder =
            ["open", "terminal", "reveal", "scope", "gather", "copy-name", "copy", "custom:0", "menu"];
        assert_eq!(menu(&folder, true), "open terminal gather copy custom:0 more");
        assert_eq!(menu(&["open", "terminal", "reveal", "menu", "properties"], false), "open reveal more");
        assert_eq!(
            menu(&["open", "admin", "favorite"], false),
            "open admin favorite",
            "nothing worth a second step"
        );
        let ids = "open new-window vs-code terminal reveal scope gather copy-path copy cut favorite custom:0 properties menu rename recycle";
        let all = ids.split(' ').map(|id| entry(id, id, IconName::None, "")).collect();
        let here = here_ones(all).iter().map(|a| a.id.to_string()).collect::<Vec<_>>().join(" ");
        assert_eq!(here, "new-window vs-code terminal gather copy-path custom:0 properties more");
    }

    #[test]
    fn the_short_menu_can_be_chosen() {
        let menu = |ids: &[&str], chosen: &[&str]| {
            let all = ids.iter().map(|id| entry(id, id, IconName::None, "")).collect();
            let chosen: Vec<String> = chosen.iter().map(|c| c.to_string()).collect();
            main_ones(all, false, &chosen).iter().map(|a| a.id.to_string()).collect::<Vec<_>>().join(" ")
        };
        let file = ["open", "terminal", "copy", "custom:0", "custom:1", "recycle"];
        assert_eq!(menu(&file, &["recycle", "custom", "gone"]), "open recycle custom:0 custom:1 more");
        assert_eq!(menu(&["open", "copy"], &["copy"]), "open copy", "nothing is left for More");
        for (id, _, _) in MENU {
            assert_ne!(id, "open");
        }
    }

    #[test]
    fn an_editor_is_offered_for_text() {
        for yes in ["main.rs", "a.TXT", "Makefile", "x.json", "logo.svg", "run.bat"] {
            assert!(is_text(Path::new(yes)), "{yes}");
        }
        for no in ["a.exe", "a.mp4", "photo.JPG", "a.docx", "a.zip", "x.dll"] {
            assert!(!is_text(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn program_and_arguments() {
        let split = |t| {
            let (p, a) = split_program(t);
            (p, a)
        };
        assert_eq!(split("code {query}"), ("code".into(), "{query}".into()));
        assert_eq!(
            split(r#""C:\My Tools\x.exe" -a "b c""#),
            (r"C:\My Tools\x.exe".into(), r#"-a "b c""#.into())
        );
        assert_eq!(split("notepad"), ("notepad".into(), String::new()));
        assert_eq!(split(r#""unclosed"#), (r#""unclosed"#.into(), String::new()));
    }

    #[test]
    fn no_second_window_after_a_timeout() {
        assert!(!did_nothing(ExplorerError::Timeout));
        use ExplorerError as E;
        for e in [E::NotStarted, E::NotFound, E::Unsupported, E::Os(-1)] {
            assert!(did_nothing(e));
        }
    }

    #[test]
    fn dangerous_commands_ask_and_cancel_comes_first() {
        for id in [CommandId::Shutdown, CommandId::Restart, CommandId::Signout] {
            let item = Item::new(Kind::Builtin { id, argument: None }, "x", "");
            assert!(needs_confirmation(&item).is_some());
        }
        let items = confirmation("Delete", IconName::Trash);
        assert_eq!(items[0].id, "cancel");
        assert!(items[1].danger);
    }
}
