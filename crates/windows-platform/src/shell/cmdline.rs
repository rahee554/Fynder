//! Command lines for custom actions: argument quoting and placeholder substitution. Pure apart from
//! locating the program.
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use super::commands::system_dir;

/// A user configured command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomAction {
    pub title: String,
    pub program: String,
    /// Arguments separated by white space; double quotes group. No escape characters, backslashes
    /// are literal. Placeholders: `{path} {paths} {name} {parent} {query} {current_folder}`.
    /// `{paths}` must stand alone and becomes one argument per target.
    pub args_template: String,
    pub working_dir: Option<String>,
    pub run_as_admin: bool,
    pub hidden: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomContext {
    pub query: String,
    pub current_folder: Option<PathBuf>,
}

/// Longest parameter string Windows accepts.
const MAX_PARAMS: usize = 32_000;
/// Interpreted by cmd even inside quotes (`" % !`, line breaks), or once a script uses the value
/// unquoted.
const BATCH_FORBIDDEN: &str = "\"%!&|<>^\r\n";
const PLACEHOLDERS: [&str; 6] = ["{path}", "{paths}", "{name}", "{parent}", "{query}", "{current_folder}"];

/// Appends one argument using the CommandLineToArgvW / MSVC runtime rules.
pub(crate) fn quote_arg(arg: &[u16], out: &mut Vec<u16>) {
    const QUOTE: u16 = b'"' as u16;
    let plain = !arg.is_empty() && !arg.iter().any(|&c| c == QUOTE || c <= b' ' as u16);
    if plain {
        out.extend_from_slice(arg);
        return;
    }
    quote_always(arg, out);
}

fn quote_always(arg: &[u16], out: &mut Vec<u16>) {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    out.push(QUOTE);
    let mut slashes = 0;
    for &c in arg {
        if c == SLASH {
            slashes += 1;
        } else {
            if c == QUOTE {
                // Double the run of backslashes and escape the quote itself.
                out.extend(std::iter::repeat_n(SLASH, slashes + 1));
            }
            slashes = 0;
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n(SLASH, slashes));
    out.push(QUOTE);
}

/// The parameter string for an argument vector (program name not included).
pub(crate) fn join_args<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> Vec<u16> {
    let mut out = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            out.push(b' ' as u16);
        }
        let w: Vec<u16> = arg.as_ref().encode_wide().collect();
        quote_arg(&w, &mut out);
    }
    out
}

fn split_template(template: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut started) = (false, false);
    for c in template.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    tokens.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if quoted {
        return Err("unbalanced quote in the argument template".into());
    }
    if started {
        tokens.push(current);
    }
    Ok(tokens)
}

fn name_of(p: &Path) -> OsString {
    p.file_name().map_or_else(|| p.as_os_str().to_owned(), |n| n.to_owned())
}

/// Single pass: substituted values are never scanned again.
fn expand(token: &str, targets: &[PathBuf], ctx: &CustomContext) -> Result<OsString, String> {
    let mut out: Vec<u16> = Vec::new();
    let mut rest = token;
    while let Some(at) = rest.find('{') {
        out.extend(rest[..at].encode_utf16());
        rest = &rest[at..];
        let Some(ph) = PLACEHOLDERS.iter().find(|p| rest.starts_with(**p)) else {
            out.push(b'{' as u16);
            rest = &rest[1..];
            continue;
        };
        let first = || targets.first().ok_or_else(|| format!("{ph} needs a selected item"));
        let value: OsString = match *ph {
            "{path}" => first()?.as_os_str().to_owned(),
            "{paths}" => return Err("{paths} must be an argument of its own".into()),
            "{name}" => name_of(first()?),
            "{parent}" => {
                let t = first()?;
                t.parent().unwrap_or(t).as_os_str().to_owned()
            }
            "{query}" => ctx.query.clone().into(),
            _ => ctx.current_folder.as_ref().ok_or("there is no current folder")?.as_os_str().to_owned(),
        };
        out.extend(value.encode_wide());
        rest = &rest[ph.len()..];
    }
    out.extend(rest.encode_utf16());
    Ok(OsString::from_wide(&out))
}

/// Finds a program without ever looking in the current or working directory. PATH can name folders
/// that others may write to, so a bare name that runs as administrator is only looked up among the
/// programs of Windows.
fn resolve_program(program: &str, elevated: bool) -> Result<PathBuf, String> {
    // Windows ignores trailing dots and spaces, so "x.bat." is still a batch file.
    let program = program.trim().trim_end_matches(['.', ' ']);
    let p = Path::new(program);
    if p.is_absolute() {
        let p = PathBuf::from(program);
        // Without an existing file and its extension Windows may add one, and run a batch file that
        // was never checked as one. `symlink_metadata` also finds app execution aliases.
        let file = p.extension().is_some() && std::fs::symlink_metadata(&p).is_ok_and(|m| !m.is_dir());
        return file.then_some(p).ok_or_else(|| format!("program not found: {program}"));
    }
    if program.is_empty() || program.contains(['\\', '/', ':']) {
        return Err(format!("program must be a full path or a bare file name: {program:?}"));
    }
    let path = if elevated { None } else { std::env::var_os("PATH") }.unwrap_or_default();
    let powershell = system_dir().join(r"WindowsPowerShell\v1.0");
    let dirs = [system_dir(), powershell].into_iter().chain(std::env::split_paths(&path));
    for dir in dirs.filter(|d| d.is_absolute()) {
        for ext in ["", ".exe", ".com", ".cmd", ".bat"] {
            if ext.is_empty() && p.extension().is_none() {
                continue;
            }
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    if elevated {
        return Err(format!("to run {program} as administrator, enter its full path"));
    }
    Err(format!("program not found: {program}"))
}

#[derive(PartialEq)]
enum Quoting {
    /// The C runtime rules, quotes only where needed.
    Normal,
    /// A batch file: `, ; =` also separate arguments, so every one is quoted.
    Batch,
    /// cmd itself, which parses its command line again: see `cmd_parameters`.
    Cmd,
}

/// Switches that may stand before `/c` or `/k`.
const CMD_SWITCHES: [&str; 11] =
    ["/d", "/s", "/q", "/a", "/u", "/e:on", "/e:off", "/f:on", "/f:off", "/v:off", "/t:0a"];
/// Commands of cmd itself that start no other program.
const CMD_BUILTINS: [&str; 21] = [
    "assoc", "cd", "chdir", "copy", "date", "del", "dir", "echo", "erase", "md", "mkdir", "mklink", "move",
    "pushd", "rd", "ren", "rename", "rmdir", "type", "ver", "vol",
];
/// These would start or prepare something that was never checked.
const CMD_REFUSED: [&str; 6] = ["call", "for", "ftype", "if", "set", "start"];

fn has_placeholder(token: &str) -> bool {
    PLACEHOLDERS.iter().any(|p| token.contains(p))
}

/// True when every placeholder is an argument of a script named with `-File`. Anything PowerShell
/// could read as code before that (`-Command` in any spelling, a bare word) is refused.
fn only_script_arguments(template: &[String]) -> bool {
    let Some(first) = template.iter().position(|t| has_placeholder(t)) else { return true };
    let mut i = 0;
    while let Some(token) = template.get(i) {
        // PowerShell takes `/` and the typographic dashes as well.
        let name = token.trim_start_matches(['-', '/', '\u{2013}', '\u{2014}', '\u{2015}']).to_lowercase();
        if name.len() == token.len() {
            return false;
        }
        // PowerShell accepts any unambiguous start of a switch name.
        let is = |full: &str, min: usize| name.len() >= min && full.starts_with(&name);
        if is("file", 1) {
            // The script itself is typed by the user, never substituted.
            return i + 1 < first;
        }
        if is("noprofile", 3)
            || is("noninteractive", 4)
            || is("nologo", 3)
            || is("noexit", 3)
            || is("sta", 3)
            || is("mta", 3)
        {
            i += 1;
        } else if name == "ep" || is("executionpolicy", 2) || is("windowstyle", 1) {
            i += 2;
        } else {
            return false;
        }
    }
    false
}

/// Programs that interpret their arguments again, where quoting alone does not protect.
fn check_interpreter(program: &Path, template: &[String], args: &[OsString]) -> Result<Quoting, String> {
    let name = program.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = name.as_str();
    let stem = name.strip_suffix(".exe").unwrap_or(name);
    let substituted = template.iter().any(|t| has_placeholder(t));
    if name.ends_with(".bat") || name.ends_with(".cmd") || stem == "cmd" {
        let bad = |s: &str| s.contains(|c| BATCH_FORBIDDEN.contains(c));
        let program_bad = stem != "cmd" && bad(&program.to_string_lossy());
        if program_bad || args.iter().any(|a| bad(&a.to_string_lossy())) {
            return Err("batch files and cmd can not safely receive the characters \" % ! & | < > ^ \
                        or line breaks"
                .into());
        }
        if stem != "cmd" {
            return Ok(Quoting::Batch);
        }
        // PowerShell would read the value as code whatever cmd quoted.
        let shell = |t: &String| {
            let t = t.to_lowercase();
            t.contains("powershell") || t.contains("pwsh")
        };
        if substituted && template.iter().any(shell) {
            return Err("run PowerShell directly, not through cmd, to pass it the selection".into());
        }
        return Ok(Quoting::Cmd);
    } else if (stem == "powershell" || stem == "pwsh") && !only_script_arguments(template) {
        return Err(
            "PowerShell placeholders are only allowed as script arguments after -File <script>".into()
        );
    } else if stem == "wt" && args.iter().any(|a| a.to_string_lossy().contains(';')) {
        return Err("Windows Terminal treats ';' as a command separator".into());
    }
    Ok(Quoting::Normal)
}

/// Text the user typed that cmd reads as one word, so it may stay as it is (`/q`, `x.txt`).
fn is_plain_word(arg: &OsString, template: &[String]) -> bool {
    let a = arg.to_string_lossy();
    !a.is_empty()
        && !has_placeholder(&a)
        && template.iter().any(|t| *t == a)
        && a.chars().all(|c| c.is_ascii_alphanumeric() || r"/\:.-_".contains(c))
}

fn push_quoted(args: &[OsString], template: &[String], keep_words: bool, out: &mut Vec<u16>) {
    for arg in args {
        if !out.is_empty() {
            out.push(b' ' as u16);
        }
        let w: Vec<u16> = arg.encode_wide().collect();
        if keep_words && is_plain_word(arg, template) {
            out.extend(w);
        } else {
            quote_always(&w, out);
        }
    }
}

/// `<switches> /d /s /c "<command> <arguments>"`. With `/s`, cmd removes exactly the added pair of
/// quotes. The command is a built-in or a program found on PATH here: cmd itself would look in the
/// working folder first, which is usually the folder of the selected file.
fn cmd_parameters(template: &[String], args: &[OsString], elevated: bool) -> Result<Vec<u16>, String> {
    let is = |t: &str, list: &[&str]| list.iter().any(|x| t.eq_ignore_ascii_case(x));
    let run = template.iter().position(|t| is(t, &["/c", "/k", "/r"]));
    let head = &template[..run.unwrap_or(template.len())];
    if !head.iter().all(|t| is(t, &CMD_SWITCHES)) {
        return Err("cmd needs /c or /k before the command".into());
    }
    let mut out = join_args(head);
    let Some(run) = run else { return Ok(out) };
    let added = ["/d", "/s"].into_iter().filter(|s| !head.iter().any(|t| t.eq_ignore_ascii_case(s)));
    for switch in added.chain([template[run].as_str()]) {
        if !out.is_empty() {
            out.push(b' ' as u16);
        }
        out.extend(switch.encode_utf16());
    }
    let Some(command) = template.get(run + 1) else { return Ok(out) };
    if has_placeholder(command) {
        return Err("the command after /c can not be a placeholder".into());
    }
    let mut line: Vec<u16> = Vec::new();
    if is(command, &CMD_BUILTINS) {
        line.extend(command.encode_utf16());
    } else if is(command, &CMD_REFUSED) {
        return Err(format!("{command} is not supported after /c; put it into a batch file"));
    } else {
        let program = resolve_program(command, elevated)?;
        if program.to_string_lossy().contains(|c| BATCH_FORBIDDEN.contains(c)) {
            return Err(format!("cmd can not safely run {}", program.display()));
        }
        quote_always(&program.as_os_str().encode_wide().collect::<Vec<_>>(), &mut line);
    }
    push_quoted(&args[run + 2..], template, true, &mut line);
    out.extend(" \"".encode_utf16());
    out.extend(line);
    out.push(b'"' as u16);
    Ok(out)
}

pub(crate) struct Prepared {
    pub program: PathBuf,
    pub params: Vec<u16>,
    pub working_dir: Option<PathBuf>,
    /// A batch file or cmd: start it under `PathOnly`.
    pub batch: bool,
}

pub(crate) fn prepare(
    action: &CustomAction,
    targets: &[PathBuf],
    ctx: &CustomContext,
) -> Result<Prepared, String> {
    if PLACEHOLDERS.iter().any(|p| action.program.contains(p)) {
        return Err("placeholders are not allowed in the program".into());
    }
    let program = resolve_program(&action.program, action.run_as_admin)?;
    // A shortcut could lead to a batch file and slip past the checks below.
    if program.extension().is_some_and(|e| ["lnk", "url", "pif"].iter().any(|x| e.eq_ignore_ascii_case(x))) {
        return Err("choose the program itself, not a shortcut".into());
    }
    let template = split_template(&action.args_template)?;
    let mut args = Vec::new();
    for token in &template {
        if token == "{paths}" {
            if targets.is_empty() {
                return Err("{paths} needs a selected item".into());
            }
            args.extend(targets.iter().map(|t| t.as_os_str().to_owned()));
        } else {
            args.push(expand(token, targets, ctx)?);
        }
    }
    if args.iter().any(|a| a.encode_wide().any(|c| c == 0)) {
        return Err("argument contains a NUL character".into());
    }
    let quoting = check_interpreter(&program, &template, &args)?;
    let params = match quoting {
        Quoting::Normal => join_args(&args),
        Quoting::Batch => {
            let mut out = Vec::new();
            push_quoted(&args, &template, false, &mut out);
            out
        }
        Quoting::Cmd => cmd_parameters(&template, &args, action.run_as_admin)?,
    };
    if params.len() > MAX_PARAMS {
        return Err("the command line is too long".into());
    }
    let batch = quoting != Quoting::Normal;
    // These start in the Windows folder (below), where a bare name would mean another item.
    if batch && action.run_as_admin && template.iter().any(|t| t.contains("{name}")) {
        return Err("as administrator, use {path} instead of {name} for batch files and cmd".into());
    }
    let own_dir = action.working_dir.as_deref().filter(|dir| !dir.trim().is_empty());
    let working_dir = match own_dir {
        // Batch files find programs in the folder they start in. `PathOnly` stops that, but programs
        // that run as administrator do not get this program's environment.
        dir if batch && action.run_as_admin && dir.is_none_or(|d| has_placeholder(d)) => Some(system_dir()),
        Some(dir) => Some(PathBuf::from(expand(dir, targets, ctx)?)),
        None => targets.first().and_then(|t| t.parent()).map(Path::to_path_buf),
    };
    Ok(Prepared { program, params, working_dir, batch })
}

/// While this exists, programs started from here find other programs on PATH only: a batch file that
/// calls `ffmpeg` must not run the `ffmpeg.bat` that lies next to the selected file. Not set for the
/// whole program, because a command prompt opened from Fynder would inherit it.
pub(crate) struct PathOnly(#[allow(dead_code)] parking_lot::MutexGuard<'static, ()>);

const PATH_ONLY: &str = "NoDefaultCurrentDirectoryInExePath";
static PATH_ONLY_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

impl PathOnly {
    /// `None` when the user already set the variable for everything.
    pub fn new() -> Option<Self> {
        let guard = PATH_ONLY_LOCK.lock();
        if std::env::var_os(PATH_ONLY).is_some() {
            return None;
        }
        // SAFETY: Windows guards the environment with a lock of its own.
        unsafe { std::env::set_var(PATH_ONLY, "1") };
        Some(Self(guard))
    }
}

impl Drop for PathOnly {
    fn drop(&mut self) {
        // SAFETY: as in `new`.
        unsafe { std::env::remove_var(PATH_ONLY) };
    }
}

/// What would run, for the confirmation dialog.
pub fn preview_command_line(
    action: &CustomAction,
    targets: &[PathBuf],
    ctx: &CustomContext,
) -> Result<String, String> {
    let p = prepare(action, targets, ctx)?;
    let mut line = join_args(&[p.program.as_os_str()]);
    if !p.params.is_empty() {
        line.push(b' ' as u16);
        line.extend(p.params);
    }
    Ok(String::from_utf16_lossy(&line))
}

#[cfg(test)]
mod tests {
    use super::super::testutil::TempDir;
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::UI::Shell::CommandLineToArgvW;

    /// What a normal Windows program receives for the given parameter string.
    fn parse(params: &[u16]) -> Vec<String> {
        let mut line: Vec<u16> = "x.exe ".encode_utf16().collect();
        line.extend_from_slice(params);
        line.push(0);
        let mut n = 0;
        // SAFETY: line is NUL terminated; the returned block is read within n and freed once.
        unsafe {
            let argv = CommandLineToArgvW(PCWSTR(line.as_ptr()), &mut n);
            assert!(!argv.is_null());
            let out = (1..n as usize).map(|i| String::from_utf16_lossy((*argv.add(i)).as_wide())).collect();
            LocalFree(Some(HLOCAL(argv as *mut _)));
            out
        }
    }

    const HOSTILE: [&str; 14] = [
        "",
        "plain",
        "with space",
        "a\"b",
        "trailing\\",
        "C:\\dir with space\\",
        "\\\"",
        "a\\\\\"b c\\\\",
        "\t\n",
        "& calc.exe",
        "%PATH% ^ | > <",
        "\" --evil \"",
        "{query}",
        "ünïcode \u{1F600}",
    ];

    #[test]
    fn quoting_round_trips() {
        assert_eq!(parse(&join_args(&HOSTILE)), HOSTILE);
        // Exhaustive over the characters that interact.
        let alphabet = ['\\', '"', ' ', 'a'];
        let mut all = vec![String::new()];
        for _ in 0..5 {
            all = all.iter().flat_map(|s| alphabet.iter().map(move |c| format!("{s}{c}"))).collect();
            for chunk in all.chunks(200) {
                assert_eq!(parse(&join_args(chunk)), chunk);
            }
        }
    }

    fn action(program: &str, template: &str) -> CustomAction {
        CustomAction { program: program.into(), args_template: template.into(), ..Default::default() }
    }

    fn args_of(a: &CustomAction, targets: &[PathBuf], ctx: &CustomContext) -> Vec<String> {
        parse(&prepare(a, targets, ctx).map(|p| p.params).expect("prepare"))
    }

    /// Empty files standing for programs; nothing is started.
    fn programs(tag: &str, names: &[&str]) -> TempDir {
        let dir = TempDir::new(tag);
        for name in names {
            std::fs::write(dir.path().join(name), "").expect("write");
        }
        dir
    }

    fn at(dir: &TempDir, name: &str) -> String {
        dir.path().join(name).to_string_lossy().into_owned()
    }

    #[test]
    fn placeholders_keep_hostile_values_as_single_arguments() {
        let targets = [PathBuf::from(r#"C:\t\a b & calc {query} %x%.txt"#), PathBuf::from(r"C:\t\-rf ; x")];
        let ctx = CustomContext { query: "\" & del *".into(), current_folder: Some(r"C:\cur dir\".into()) };
        let dir = programs("args", &["tool.exe"]);
        let a = action(
            &at(&dir, "tool.exe"),
            r#"{path} --name={name} "{parent}" {query} {current_folder} {paths} {nope}"#,
        );
        assert_eq!(
            args_of(&a, &targets, &ctx),
            [
                r"C:\t\a b & calc {query} %x%.txt",
                "--name=a b & calc {query} %x%.txt",
                r"C:\t",
                "\" & del *",
                r"C:\cur dir\",
                r"C:\t\a b & calc {query} %x%.txt",
                r"C:\t\-rf ; x",
                "{nope}",
            ]
        );
    }

    #[test]
    fn rejected_templates() {
        let t = [PathBuf::from(r"C:\t\f.txt")];
        let ctx = CustomContext::default();
        let err = |p: &str, a: &str, t: &[PathBuf]| prepare(&action(p, a), t, &ctx).is_err();
        assert!(err("{path}", "", &t));
        assert!(err(r"C:\x\{name}.exe", "", &t));
        let dir = programs("rejected", &["a.exe", "a.lnk"]);
        let exe = at(&dir, "a.exe");
        assert!(!err(&exe, "{path}", &t));
        assert!(err(&exe, "x{paths}", &t));
        assert!(err(&exe, "\"unbalanced", &t));
        assert!(err(&exe, "{path}", &[]));
        assert!(err(&exe, "{current_folder}", &t));
        assert!(err(r"sub\a.exe", "", &t));
        assert!(err("no-such-program-sf11", "", &t));
        assert!(err(&at(&dir, "a.lnk"), "", &t));
    }

    #[test]
    fn batch_and_interpreter_rules() {
        let ctx = CustomContext::default();
        let dir =
            programs("batch", &["run.bat", "go.CMD", "run.exe", "wt.exe", "pwsh.exe", "powershell.exe"]);
        let cmd = system_dir().join("cmd.exe").to_string_lossy().into_owned();
        let batch = [at(&dir, "run.bat"), at(&dir, "go.CMD"), at(&dir, "run.bat. "), cmd];
        for bad in ["\"", "%", "!", "&", "|", "<", ">", "^", "\r", "\n"] {
            let t = [PathBuf::from(format!(r"C:\t\a{bad}b"))];
            for program in &batch {
                assert!(prepare(&action(program, "{path}"), &t, &ctx).is_err(), "{program} {bad:?}");
            }
            assert!(prepare(&action(&at(&dir, "run.exe"), "{path}"), &t, &ctx).is_ok());
        }
        let t = [PathBuf::from(r"C:\t\a b;c")];
        let ok = |name: &str, args: &str| prepare(&action(&at(&dir, name), args), &t, &ctx).is_ok();
        assert!(ok("run.bat", "{path}"));
        assert!(!ok("wt.exe", "-d {path}"));
        assert!(!ok("pwsh.exe", "-Command {path}"));
        assert!(!ok("powershell.exe", "{path}"));
        assert!(ok("powershell.exe", r"-File C:\s.ps1 {path}"));
    }

    #[test]
    fn a_batch_file_can_not_be_named_without_its_extension() {
        let dir = programs("noext", &["run.bat", "plain"]);
        let t = [PathBuf::from(r"C:\t\a&calc.txt")];
        for program in ["run", "run.", "plain", "missing.exe"] {
            let a = action(&at(&dir, program), "{path}");
            assert!(prepare(&a, &t, &CustomContext::default()).is_err(), "{program}");
        }
    }

    #[test]
    fn batch_and_cmd_arguments_are_always_quoted() {
        let dir = programs("quoted", &["run.bat", "run.exe"]);
        let t = [PathBuf::from(r"C:\t\a,b;c=d")];
        let line = |program: &str, template: &str| {
            let p = prepare(&action(program, template), &t, &CustomContext::default()).map(|p| p.params);
            String::from_utf16_lossy(&p.expect("prepare"))
        };
        assert_eq!(line(&at(&dir, "run.bat"), "-v {path}"), r#""-v" "C:\t\a,b;c=d""#);
        assert_eq!(line("cmd", "/c type {path} x,y"), r#"/d /s /c "type "C:\t\a,b;c=d" "x,y"""#);
        assert_eq!(line(&at(&dir, "run.exe"), "-v {path}"), r"-v C:\t\a,b;c=d");
    }

    #[test]
    fn powershell_values_are_never_code() {
        let dir = programs("pwsh", &["powershell.exe", "pwsh.exe"]);
        let t = [PathBuf::from(r"C:\t\a;calc")];
        let ok = |program: &str, args: &str| {
            prepare(&action(&at(&dir, program), args), &t, &CustomContext::default()).is_ok()
        };
        for bad in [
            "-Command {path}",
            "-c {path}",
            "/c {path}",
            "--command {path}",
            "-Com dir {path}",
            "-EncodedCommand {path}",
            "-e {path}",
            "-ec {path}",
            "-Command Get-ChildItem -File -Path {path}",
            "Get-ChildItem -File -Path {path}",
            "-ExecutionPolicy {path} -File C:\\s.ps1",
            "-File {path}",
            "{path}",
        ] {
            assert!(!ok("powershell.exe", bad), "{bad}");
            assert!(!ok("pwsh.exe", bad), "{bad}");
        }
        assert!(ok("pwsh.exe", r"-NoProfile -ep Bypass -w Hidden -File C:\s.ps1 -Path {path}"));
        assert!(ok("powershell.exe", r"-nop -noni -ExecutionPolicy RemoteSigned -f C:\s.ps1 {path}"));
        // Without a placeholder the line is the user's own.
        assert!(ok("powershell.exe", "-Command Get-Date"));
    }

    #[test]
    fn administrators_name_programs_in_full() {
        let dir = programs("admin", &["run.bat", "tool.exe"]);
        let t = [dir.path().join("a b.txt")];
        let run = |program: &str, args: &str, working_dir: Option<&str>| {
            let a = CustomAction {
                run_as_admin: true,
                working_dir: working_dir.map(Into::into),
                ..action(program, args)
            };
            prepare(&a, &t, &CustomContext::default())
        };
        // Cargo sets PATH so that its own folder is on it: found there, but not for an administrator.
        assert!(resolve_program("cargo", false).is_ok());
        assert!(run("cargo", "", None).is_err());
        assert!(run("notepad.exe", "{path}", None).is_ok());
        assert!(run("powershell", r"-File C:\s.ps1 {path}", None).is_ok());
        assert!(run("cmd", "/c no-such-program-sf16 {path}", None).is_err());

        // The folder of the selected file is not where an elevated batch file starts.
        let start = |program: &str, dir: Option<&str>| run(program, "", dir).expect("prepare").working_dir;
        let (bat, exe) = (at(&dir, "run.bat"), at(&dir, "tool.exe"));
        assert_eq!(start(&bat, None), Some(system_dir()));
        assert_eq!(start(&bat, Some("{parent}")), Some(system_dir()));
        assert_eq!(start(&bat, Some(r"C:\work")), Some(r"C:\work".into()));
        assert_eq!(start(&exe, None), Some(dir.path().into()));
        // `rd /s /q config` in the Windows folder would remove another folder than the selected one.
        for (program, args) in [("cmd", "/c rd /s /q {name}"), (bat.as_str(), "--on={name}")] {
            assert!(run(program, args, None).is_err(), "{program} {args}");
        }
        assert!(run("cmd", "/c rd /s /q {path}", None).is_ok());
        assert!(run(&exe, "{name}", None).is_ok());
    }

    #[test]
    fn only_batch_files_start_with_the_path_rule() {
        let dir = programs("pathonly", &["run.bat", "tool.exe"]);
        let batch = |program: &str| {
            prepare(&action(program, ""), &[], &CustomContext::default()).expect("prepare").batch
        };
        assert!(batch(&at(&dir, "run.bat")) && batch("cmd") && !batch(&at(&dir, "tool.exe")));
        let before = std::env::var_os(PATH_ONLY);
        let guard = PathOnly::new();
        assert!(std::env::var_os(PATH_ONLY).is_some());
        drop(guard);
        assert_eq!(std::env::var_os(PATH_ONLY), before);
    }

    #[test]
    fn cmd_runs_only_what_was_resolved() {
        let dir = programs("cmd", &["my tool.exe"]);
        let t = [PathBuf::from(r"C:\t\a b.mp4")];
        let line = |args: &str| {
            let p = prepare(&action("cmd", args), &t, &CustomContext::default());
            p.map(|p| String::from_utf16_lossy(&p.params))
        };
        let system = system_dir().display().to_string().to_lowercase();
        let found = line("/c where {path}").expect("found on PATH").to_lowercase();
        assert_eq!(found, format!(r#"/d /s /c ""{system}\where.exe" "c:\t\a b.mp4"""#));
        // A program with a space in its path keeps its quotes inside the added pair.
        let tool = at(&dir, "my tool.exe");
        assert_eq!(
            line(&format!(r#"/q /k "{tool}" -i {{path}}"#)).expect("full path"),
            format!(r#"/q /d /s /k ""{tool}" -i "C:\t\a b.mp4"""#)
        );
        for bad in [
            "/c no-such-program-sf16 {path}",
            r"/c .\where.exe {path}",
            "/c call where {path}",
            "/c set x={path}",
            "/c start where {path}",
            "/c {path}",
            "/cwhere {path}",
            "/v:on /c echo {path}",
            "{path}",
            "/c powershell -Command {path}",
            r#"/c "where /q" {path}"#,
        ] {
            assert!(line(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn bare_names_lose_trailing_dots_before_the_rules() {
        for name in ["cmd.exe.", "cmd.. ", "cmd.exe . "] {
            let p = resolve_program(name, false).expect(name);
            assert!(p.to_string_lossy().to_lowercase().ends_with(r"\cmd.exe"), "{p:?}");
            let t = [PathBuf::from(r"C:\t\a&b")];
            assert!(prepare(&action(name, "/c echo {path}"), &t, &CustomContext::default()).is_err());
        }
    }

    #[test]
    fn preview_line_and_bare_program_lookup() {
        let t = [PathBuf::from(r"C:\t\a b.txt")];
        let line = preview_command_line(&action("notepad", "{path}"), &t, &CustomContext::default())
            .expect("preview");
        assert!(line.to_lowercase().contains("notepad.exe"), "{line}");
        assert!(line.ends_with(r#" "C:\t\a b.txt""#), "{line}");
    }
}
