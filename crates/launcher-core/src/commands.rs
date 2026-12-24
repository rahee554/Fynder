//! Built-in launcher commands as data, plus parsing of `keyword argument` input. Execution lives in
//! the Windows layer. Owner: SF-12.

use crate::clean::{clean_text, folded};
use crate::settings::UserCommand;

/// Where a command is offered. `ExplorerOnly` needs a current folder from Explorer or a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandScope {
    ExplorerOnly,
    #[default]
    #[serde(other)]
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandId {
    Options,
    ParentFolder,
    Mkdir,
    Touch,
    Cmd,
    CmdAdmin,
    PowerShell,
    PowerShellAdmin,
    Terminal,
    Lock,
    Sleep,
    Shutdown,
    Restart,
    Signout,
    Uninstall,
    Connections,
    Hosts,
    TaskManager,
    Control,
    EnvVariables,
    EmptyBin,
    ToggleHidden,
    ToggleExtensions,
    RebuildIndex,
    PauseResumeIndexing,
    ReloadApps,
    Exit,
}

impl CommandId {
    pub fn as_str(self) -> &'static str {
        BUILTINS.iter().find(|b| b.id == self).map(|b| b.name).unwrap_or("")
    }

    /// Parses the stable name written to settings (`"cmd_admin"`).
    pub fn from_name(name: &str) -> Option<CommandId> {
        BUILTINS.iter().find(|b| b.name == name).map(|b| b.id)
    }
}

/// One row of the built-in table.
pub struct Builtin {
    pub id: CommandId,
    /// Stable settings name.
    pub name: &'static str,
    /// Lower case keywords; the first is the canonical one.
    pub keywords: &'static [&'static str],
    pub title: &'static str,
    pub scope: CommandScope,
    /// Accepts one argument, a new file or folder name.
    pub takes_name: bool,
    /// Asks before running (shutdown, restart, sign out, empty bin).
    pub needs_confirmation: bool,
    /// Runs with administrator rights, which the launcher never grants silently.
    pub elevated: bool,
}

const fn b(
    id: CommandId,
    name: &'static str,
    keywords: &'static [&'static str],
    title: &'static str,
) -> Builtin {
    Builtin {
        id,
        name,
        keywords,
        title,
        scope: CommandScope::Any,
        takes_name: false,
        needs_confirmation: false,
        elevated: false,
    }
}

pub const BUILTINS: &[Builtin] = &[
    b(CommandId::Options, "options", &["options", "settings"], "Open launcher options"),
    Builtin {
        scope: CommandScope::ExplorerOnly,
        ..b(CommandId::ParentFolder, "parent_folder", &[".."], "Go to parent folder")
    },
    Builtin {
        scope: CommandScope::ExplorerOnly,
        takes_name: true,
        ..b(CommandId::Mkdir, "mkdir", &["mkdir", "md"], "Create folder in the current folder")
    },
    Builtin {
        scope: CommandScope::ExplorerOnly,
        takes_name: true,
        ..b(CommandId::Touch, "touch", &["touch", "newfile"], "Create empty file in the current folder")
    },
    b(CommandId::Cmd, "cmd", &["cmd"], "Command prompt"),
    Builtin {
        elevated: true,
        ..b(CommandId::CmdAdmin, "cmd_admin", &["cmda"], "Command prompt (administrator)")
    },
    b(CommandId::PowerShell, "powershell", &["psh", "powershell"], "PowerShell"),
    Builtin {
        elevated: true,
        ..b(CommandId::PowerShellAdmin, "powershell_admin", &["psha"], "PowerShell (administrator)")
    },
    b(CommandId::Terminal, "terminal", &["terminal", "wt"], "Windows Terminal"),
    b(CommandId::Lock, "lock", &["lock"], "Lock computer"),
    b(CommandId::Sleep, "sleep", &["sleep"], "Sleep"),
    Builtin { needs_confirmation: true, ..b(CommandId::Shutdown, "shutdown", &["shutdown"], "Shut down") },
    Builtin {
        needs_confirmation: true,
        ..b(CommandId::Restart, "restart", &["restart", "reboot"], "Restart")
    },
    Builtin {
        needs_confirmation: true,
        ..b(CommandId::Signout, "signout", &["signout", "logoff"], "Sign out")
    },
    b(CommandId::Uninstall, "uninstall", &["uninstall"], "Apps and features"),
    b(CommandId::Connections, "connections", &["connections", "ncpa"], "Network connections"),
    b(CommandId::Hosts, "hosts", &["hosts"], "Open hosts file"),
    b(CommandId::TaskManager, "task_manager", &["taskmgr", "tasks"], "Task Manager"),
    b(CommandId::Control, "control", &["control"], "Control Panel"),
    b(CommandId::EnvVariables, "env_variables", &["env"], "Environment variables"),
    Builtin {
        needs_confirmation: true,
        ..b(CommandId::EmptyBin, "empty_bin", &["emptybin", "recycle"], "Empty Recycle Bin")
    },
    b(CommandId::ToggleHidden, "toggle_hidden", &["hidden"], "Toggle hidden files"),
    b(CommandId::ToggleExtensions, "toggle_extensions", &["ext"], "Toggle file extensions"),
    b(CommandId::RebuildIndex, "rebuild_index", &["rebuild"], "Rebuild index"),
    b(
        CommandId::PauseResumeIndexing,
        "pause_resume_indexing",
        &["pause", "resume"],
        "Pause or resume indexing",
    ),
    b(CommandId::ReloadApps, "reload_apps", &["reload"], "Reload applications"),
    b(CommandId::Exit, "exit", &["exit", "quit"], "Exit launcher"),
];

/// A built-in command matched by keyword, with its optional name argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandMatch {
    pub id: CommandId,
    /// Present for `takes_name` commands when the user typed a name.
    pub argument: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    /// The keyword matched but the name can not be a file name on Windows.
    BadName(&'static str),
}

/// Resolves `input` against the built-in table. `Ok(None)` means no command matched and normal
/// search should run. Disabled commands never match.
pub fn resolve_builtin(
    input: &str,
    in_explorer: bool,
    disabled: &[CommandId],
) -> Result<Option<CommandMatch>, CommandError> {
    let trimmed = input.trim();
    let (word, rest) = split_word(trimmed);
    let word = folded(word);
    if word.is_empty() {
        return Ok(None);
    }
    let Some(entry) = BUILTINS.iter().find(|e| e.keywords.contains(&word.as_str())) else {
        return Ok(None);
    };
    if (entry.scope == CommandScope::ExplorerOnly && !in_explorer) || disabled.contains(&entry.id) {
        return Ok(None);
    }
    if rest.is_empty() {
        return Ok(Some(CommandMatch { id: entry.id, argument: None }));
    }
    if !entry.takes_name {
        return Ok(None);
    }
    validate_name(rest).map_err(CommandError::BadName)?;
    Ok(Some(CommandMatch { id: entry.id, argument: Some(rest.to_string()) }))
}

/// A user command matched by keyword. The template is data; the caller decides how to run it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserMatch<'a> {
    pub command: &'a UserCommand,
    pub argument: Option<String>,
}

/// Resolves input against enabled user commands whose scope allows `in_explorer`.
pub fn resolve_user<'a>(
    input: &str,
    commands: &'a [UserCommand],
    in_explorer: bool,
) -> Option<UserMatch<'a>> {
    let (word, rest) = split_word(input.trim());
    let word = folded(word);
    if word.is_empty() {
        return None;
    }
    let command = commands.iter().find(|c| c.enabled && folded(&c.keyword) == word)?;
    if command.scope == CommandScope::ExplorerOnly && !in_explorer {
        return None;
    }
    let argument = clean_text(rest, 1024);
    Some(UserMatch { command, argument })
}

/// Checks that `name` can be created as a file or folder name on Windows: no reserved characters,
/// no device names, no trailing dot or space, at most 255 characters.
pub fn validate_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("name is empty");
    }
    if name.chars().count() > 255 {
        return Err("name is longer than 255 characters");
    }
    if name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)) {
        return Err("name contains a character that is not allowed in file names");
    }
    if name == "." || name == ".." {
        return Err("name is a reserved relative path");
    }
    if name.starts_with(char::is_whitespace) || name.ends_with(['.', ' ']) {
        return Err("name starts with a space or ends with a dot or space");
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Err("name is a reserved Windows device name");
    }
    Ok(())
}

fn split_word(s: &str) -> (&str, &str) {
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim()),
        None => (s, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_has_unique_names_and_keywords() {
        let mut names: Vec<&str> = BUILTINS.iter().map(|b| b.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), BUILTINS.len());
        let mut kws: Vec<&str> = BUILTINS.iter().flat_map(|b| b.keywords.iter().copied()).collect();
        let total = kws.len();
        kws.sort_unstable();
        kws.dedup();
        assert_eq!(kws.len(), total, "a keyword belongs to two commands");
        assert_eq!(BUILTINS.len(), 27);
    }

    #[test]
    fn confirmation_and_elevation_flags() {
        let confirm: Vec<CommandId> =
            BUILTINS.iter().filter(|b| b.needs_confirmation).map(|b| b.id).collect();
        assert_eq!(
            confirm,
            vec![CommandId::Shutdown, CommandId::Restart, CommandId::Signout, CommandId::EmptyBin]
        );
        let elevated: Vec<&str> = BUILTINS.iter().filter(|b| b.elevated).map(|b| b.name).collect();
        assert_eq!(elevated, vec!["cmd_admin", "powershell_admin"]);
    }

    #[test]
    fn name_round_trip() {
        for b in BUILTINS {
            assert_eq!(CommandId::from_name(b.name), Some(b.id));
            assert_eq!(b.id.as_str(), b.name);
        }
        assert_eq!(CommandId::from_name("nope"), None);
    }

    #[test]
    fn resolves_keywords_case_insensitively() {
        let m = resolve_builtin("  PSHA  ", false, &[]).unwrap().unwrap();
        assert_eq!(m, CommandMatch { id: CommandId::PowerShellAdmin, argument: None });
        assert_eq!(resolve_builtin("shutdown", false, &[]).unwrap().unwrap().id, CommandId::Shutdown);
        assert_eq!(resolve_builtin("ncpa", false, &[]).unwrap().unwrap().id, CommandId::Connections);
    }

    #[test]
    fn no_match_for_plain_words_and_stray_arguments() {
        assert_eq!(resolve_builtin("", false, &[]), Ok(None));
        assert_eq!(resolve_builtin("sleepy", false, &[]), Ok(None));
        assert_eq!(resolve_builtin("lock now", false, &[]), Ok(None));
        assert_eq!(resolve_builtin("   ", true, &[]), Ok(None));
    }

    #[test]
    fn explorer_only_and_disabled_commands() {
        assert_eq!(resolve_builtin("mkdir", false, &[]), Ok(None));
        assert_eq!(resolve_builtin("..", false, &[]), Ok(None));
        assert_eq!(resolve_builtin("..", true, &[]).unwrap().unwrap().id, CommandId::ParentFolder);
        assert_eq!(resolve_builtin("exit", false, &[CommandId::Exit]), Ok(None));
    }

    #[test]
    fn mkdir_takes_a_checked_name() {
        let m = resolve_builtin("mkdir New Folder", true, &[]).unwrap().unwrap();
        assert_eq!(m.argument.as_deref(), Some("New Folder"));
        assert_eq!(resolve_builtin("md", true, &[]).unwrap().unwrap().argument, None);
        assert_eq!(
            resolve_builtin("touch a|b", true, &[]),
            Err(CommandError::BadName("name contains a character that is not allowed in file names"))
        );
        assert!(resolve_builtin("mkdir CON", true, &[]).is_err());
        assert!(resolve_builtin("mkdir ..", true, &[]).is_err());
    }

    #[test]
    fn name_rules_hostile_inputs() {
        assert!(validate_name("report.txt").is_ok());
        assert!(validate_name("ünïcode 漢字").is_ok());
        for bad in [
            "", ".", "..", "a/b", "a\\b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a|b", "x.", "x ", " x", "con",
            "CON.txt", "nul", "com1", "LPT9.log", "a\u{7}b",
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?} should be rejected");
        }
        assert!(validate_name("com10").is_ok(), "com10 is not a reserved name");
        assert!(validate_name(&"a".repeat(255)).is_ok());
        assert!(validate_name(&"a".repeat(256)).is_err());
    }

    #[test]
    fn user_commands_resolve_by_keyword_and_scope() {
        let cmds = vec![UserCommand {
            keyword: "Edit".into(),
            title: "Edit".into(),
            template: "notepad {path}".into(),
            scope: CommandScope::ExplorerOnly,
            enabled: true,
        }];
        let hit = resolve_user("edit file.txt", &cmds, true).unwrap();
        assert_eq!(hit.argument.as_deref(), Some("file.txt"));
        assert!(resolve_user("edit", &cmds, false).is_none());
        let disabled = vec![UserCommand { enabled: false, ..cmds[0].clone() }];
        assert!(resolve_user("edit", &disabled, true).is_none());
    }
}
