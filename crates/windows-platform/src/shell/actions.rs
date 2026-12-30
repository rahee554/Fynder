//! Typed actions on files. Paths are always passed as typed values, never built into a shell string.
use std::fmt;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, ERROR_CANCELLED, HANDLE, HWND, POINT};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_ALL, CLSCTX_INPROC_SERVER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IFileOperationProgressSink, ILFindLastID, IShellItem, IShellLinkW,
    SHCreateItemFromParsingName, SHOpenFolderAndSelectItems, SHOpenWithDialog, SHQueryRecycleBinW,
    ShellExecuteExW, ShellLink, DROPFILES, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_WANTNUKEWARNING,
    OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO, SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST,
    SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHQUERYRBINFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, SW_HIDE, SW_SHOWNORMAL, WINDOW_EX_STYLE, WINDOW_STYLE,
};

use super::cmdline::{self, CustomAction, CustomContext};
use super::commands::system_dir;
use super::sink::recycle_only;
use super::{hwnd, is_removable_or_remote, wide, ComGuard, Pidl};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    OpenAsAdmin,
    OpenWith,
    Reveal,
    CopyPath,
    CopyName,
    CopyFiles,
    CutFiles,
    Recycle,
    Rename {
        new_name: String,
    },
    Properties,
    OpenTerminal,
    OpenTerminalAdmin,
    /// A folder in an Explorer window of its own.
    OpenNewWindow,
    /// In this program, which gets the path as its only argument. See `editor::vs_code`.
    OpenIn {
        program: PathBuf,
    },
    /// The single target is the folder to create in.
    NewFolder {
        name: String,
    },
    NewFile {
        name: String,
    },
    CopyTo {
        dir: PathBuf,
    },
    MoveTo {
        dir: PathBuf,
    },
    CreateShortcut,
    /// The caller has already shown `cmdline::preview_command_line` where a confirmation is due.
    RunCustom {
        action: CustomAction,
        context: CustomContext,
    },
}

/// One item as it was shown to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    /// When known, the item must still be a folder / a file.
    pub is_dir: Option<bool>,
}

impl Target {
    pub fn new(path: impl Into<PathBuf>, is_dir: bool) -> Target {
        Target { path: path.into(), is_dir: Some(is_dir) }
    }
    /// From `search_core::types::Hit::path_wide`.
    pub fn from_wide(path: &[u16], is_dir: bool) -> Target {
        let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
        Target::new(std::ffi::OsString::from_wide(&path[..len]), is_dir)
    }
}

impl From<PathBuf> for Target {
    fn from(path: PathBuf) -> Target {
        Target { path, is_dir: None }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The user closed a Windows dialog or declined a prompt.
    Cancelled,
    /// New or renamed items.
    Created(Vec<PathBuf>),
}

#[derive(Debug)]
pub enum ActionError {
    /// Gone, or no longer the kind of item that was shown.
    NotFound(PathBuf),
    NoTargets,
    InvalidName(String),
    Exists(PathBuf),
    /// Deleting would be permanent.
    NoRecycleBin(PathBuf),
    Cancelled,
    Refused(String),
    Windows(windows::core::Error),
    Io(std::io::Error),
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ActionError::NotFound(p) => write!(f, "{} no longer exists", p.display()),
            ActionError::NoTargets => f.write_str("nothing is selected"),
            ActionError::InvalidName(n) => write!(f, "{n:?} is not a valid file name"),
            ActionError::Exists(p) => write!(f, "{} already exists", p.display()),
            ActionError::NoRecycleBin(p) => {
                write!(f, "{} can not go to the Recycle Bin, so it was not deleted", p.display())
            }
            ActionError::Cancelled => f.write_str("cancelled"),
            ActionError::Refused(why) => f.write_str(why),
            ActionError::Windows(e) => write!(f, "{}", e.message()),
            ActionError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ActionError {}

impl From<windows::core::Error> for ActionError {
    fn from(e: windows::core::Error) -> Self {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            ActionError::Cancelled
        } else {
            ActionError::Windows(e)
        }
    }
}

impl From<std::io::Error> for ActionError {
    fn from(e: std::io::Error) -> Self {
        ActionError::Io(e)
    }
}

/// Rejects paths Windows would silently turn into a different one.
pub(super) fn check_path(path: &Path) -> Result<(), ActionError> {
    let odd = |c: Component| match c {
        Component::Normal(n) => matches!(n.encode_wide().last(), Some(0x20 | 0x2E)),
        Component::CurDir | Component::ParentDir => true,
        _ => false,
    };
    let text = path.as_os_str();
    if !path.is_absolute()
        || text.encode_wide().any(|c| c == 0)
        || path.to_string_lossy().starts_with(r"\\.\")
        || path.components().any(odd)
    {
        return Err(ActionError::Refused(format!("unsupported path: {}", path.display())));
    }
    Ok(())
}

/// True when the target is (still) a folder.
pub(super) fn verify(target: &Target) -> Result<bool, ActionError> {
    check_path(&target.path)?;
    let meta =
        std::fs::symlink_metadata(&target.path).map_err(|_| ActionError::NotFound(target.path.clone()))?;
    let is_dir = meta.file_attributes() & 0x10 != 0;
    if target.is_dir.is_some_and(|shown| shown != is_dir) {
        return Err(ActionError::NotFound(target.path.clone()));
    }
    Ok(is_dir)
}

/// A drive root such as `E:\` whose letter is in `mask`. Opening one that is locked by BitLocker asks
/// for the key, but reading anything about it fails before that.
fn is_drive_in(mask: u32, path: &Path) -> bool {
    match path.as_os_str().as_encoded_bytes() {
        [l, b':', b'\\'] if l.is_ascii_alphabetic() => mask & (1 << (l.to_ascii_uppercase() - b'A')) != 0,
        _ => false,
    }
}

/// Whether Windows takes this as the name of a file.
pub fn is_valid_name(name: &str) -> bool {
    valid_name(name).is_ok()
}

pub(crate) fn valid_name(name: &str) -> Result<(), ActionError> {
    let base = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        // Windows also takes the superscript digits as port numbers.
        || base.strip_prefix("COM").or_else(|| base.strip_prefix("LPT")).is_some_and(|n| {
            let mut n = n.chars();
            n.next().is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c)) && n.next().is_none()
        });
    if name.is_empty()
        || name.encode_utf16().count() > 255
        || name.contains(|c: char| c < ' ' || r#"\/:*?"<>|"#.contains(c))
        || name.ends_with(['.', ' '])
        || device
    {
        return Err(ActionError::InvalidName(name.into()));
    }
    Ok(())
}

pub fn execute(action: &Action, targets: &[Target], owner_hwnd: isize) -> Result<Outcome, ActionError> {
    let _com = ComGuard::new();
    // A custom action may need no selection at all.
    if targets.is_empty() && !matches!(action, Action::RunCustom { .. }) {
        return Err(ActionError::NoTargets);
    }
    let mut dirs = Vec::with_capacity(targets.len());
    for t in targets {
        let unread = *action == Action::Open && is_drive_in(crate::sys::drive_mask(), &t.path);
        dirs.push(unread || verify(t)?);
    }
    match run(action, targets, &dirs, owner_hwnd) {
        Err(ActionError::Cancelled) => Ok(Outcome::Cancelled),
        other => other,
    }
}

fn run(action: &Action, targets: &[Target], dirs: &[bool], owner: isize) -> Result<Outcome, ActionError> {
    let paths = || targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
    match action {
        Action::Open | Action::OpenAsAdmin => {
            let verb = matches!(action, Action::OpenAsAdmin).then_some("runas");
            for t in targets {
                open_item(&t.path, verb, owner)?;
            }
        }
        Action::Properties => {
            for t in targets.iter().take(10) {
                open_item(&t.path, Some("properties"), owner)?;
            }
        }
        Action::OpenWith => {
            let file = wide(&targets[0].path);
            let info = OPENASINFO {
                pcszFile: PCWSTR(file.as_ptr()),
                pcszClass: PCWSTR::null(),
                oaifInFlags: OAIF_EXEC | OAIF_ALLOW_REGISTRATION,
            };
            // SAFETY: info points at a NUL terminated string that outlives the dialog.
            unsafe { SHOpenWithDialog(hwnd(owner), &info)? };
        }
        Action::Reveal => reveal(targets)?,
        Action::CopyPath => set_clipboard_text(&joined(targets, |p| p.as_os_str()), owner)?,
        Action::CopyName => {
            set_clipboard_text(&joined(targets, |p| p.file_name().unwrap_or(p.as_os_str())), owner)?
        }
        Action::CopyFiles => set_clipboard_files(&paths(), false, owner)?,
        Action::CutFiles => set_clipboard_files(&paths(), true, owner)?,
        Action::Recycle => recycle(&paths(), owner)?,
        Action::Rename { new_name } => return rename(&targets[0].path, new_name, owner),
        Action::OpenTerminal | Action::OpenTerminalAdmin => {
            let t = &targets[0].path;
            let dir = if dirs[0] { t.as_path() } else { t.parent().unwrap_or(t) };
            open_terminal(dir, matches!(action, Action::OpenTerminalAdmin), owner)?;
        }
        Action::OpenNewWindow => {
            // A verb of Windows itself; where it was removed, the ordinary way still opens the folder.
            if open_item(&targets[0].path, Some("opennewwindow"), owner).is_err() {
                open_item(&targets[0].path, None, owner)?;
            }
        }
        Action::OpenIn { program } => open_in(program, &targets[0].path, owner)?,
        Action::NewFolder { name } | Action::NewFile { name } => {
            valid_name(name)?;
            if !dirs[0] {
                return Err(ActionError::NotFound(targets[0].path.clone()));
            }
            let new = targets[0].path.join(name);
            let made = if matches!(action, Action::NewFolder { .. }) {
                std::fs::create_dir(&new)
            } else {
                std::fs::OpenOptions::new().write(true).create_new(true).open(&new).map(drop)
            };
            made.map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => ActionError::Exists(new.clone()),
                _ => e.into(),
            })?;
            return Ok(Outcome::Created(vec![new]));
        }
        Action::CopyTo { dir } | Action::MoveTo { dir } => {
            if !verify(&Target::from(dir.clone()))? {
                return Err(ActionError::NotFound(dir.clone()));
            }
            transfer(&paths(), dir, matches!(action, Action::MoveTo { .. }), owner, None)?;
        }
        Action::CreateShortcut => {
            let mut made = Vec::new();
            for (t, &is_dir) in targets.iter().zip(dirs) {
                made.push(create_shortcut(&t.path, is_dir)?);
            }
            return Ok(Outcome::Created(made));
        }
        Action::RunCustom { action, context } => {
            let p = cmdline::prepare(action, &paths(), context).map_err(ActionError::Refused)?;
            let program = wide(&p.program);
            let mut params = p.params;
            params.push(0);
            let dir = p.working_dir.map(wide);
            let verb = action.run_as_admin.then(|| wide("runas"));
            let mut info = execute_info(owner, verb.as_deref(), dir.as_deref());
            info.lpFile = PCWSTR(program.as_ptr());
            info.lpParameters = PCWSTR(params.as_ptr());
            if action.hidden {
                info.nShow = SW_HIDE.0;
            }
            // Programs that run as administrator do not inherit it, and the prompt can stay open long.
            let _path_only = (p.batch && !action.run_as_admin).then(cmdline::PathOnly::new);
            // SAFETY: every string is NUL terminated and outlives the call.
            unsafe { ShellExecuteExW(&mut info)? };
        }
    }
    Ok(Outcome::Done)
}

fn execute_info(owner: isize, verb: Option<&[u16]>, dir: Option<&[u16]>) -> SHELLEXECUTEINFOW {
    SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // NOASYNC: the worker may have no message loop. NO_UI: errors come back to the caller.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: hwnd(owner).unwrap_or_default(),
        lpVerb: verb.map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        lpDirectory: dir.map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    }
}

/// Runs a verb on the exact item (by id list, so no name guessing or PATH search happens).
fn invoke_pidl(pidl: &Pidl, verb: Option<&str>, dir: Option<&Path>, owner: isize) -> Result<(), ActionError> {
    let verb = verb.map(wide);
    let dir = dir.map(wide);
    let mut info = execute_info(owner, verb.as_deref(), dir.as_deref());
    info.fMask |= SEE_MASK_INVOKEIDLIST;
    info.lpIDList = pidl.0.cast();
    // SAFETY: the pidl and strings outlive the call.
    unsafe { ShellExecuteExW(&mut info)? };
    Ok(())
}

fn open_item(path: &Path, verb: Option<&str>, owner: isize) -> Result<(), ActionError> {
    let pidl = Pidl::parse(path)?;
    invoke_pidl(&pidl, verb, path.parent(), owner)
}

/// For application entries (`shell:AppsFolder\...` or a full path).
pub(crate) fn open_shell_name(name: &str, verb: Option<&str>) -> Result<(), ActionError> {
    let _com = ComGuard::new();
    let pidl = Pidl::parse(name).map_err(|_| ActionError::NotFound(name.into()))?;
    let path = Path::new(name);
    invoke_pidl(&pidl, verb, path.parent().filter(|_| path.is_absolute()), 0)
}

fn reveal(targets: &[Target]) -> Result<(), ActionError> {
    let mut groups: Vec<(&Path, Vec<&Path>)> = Vec::new();
    for t in targets {
        let Some(parent) = t.path.parent() else {
            // A drive root: just open it.
            open_item(&t.path, None, 0)?;
            continue;
        };
        match groups.iter_mut().find(|g| g.0 == parent) {
            Some(g) => g.1.push(&t.path),
            None => groups.push((parent, vec![&t.path])),
        }
    }
    for (parent, items) in groups {
        let folder = Pidl::parse(parent)?;
        let children = items.iter().map(Pidl::parse).collect::<windows::core::Result<Vec<_>>>()?;
        let last: Vec<*const ITEMIDLIST> = children
            .iter()
            // SAFETY: each pidl is valid and lives in `children` until after the call below.
            .map(|p| unsafe { ILFindLastID(p.0) }.cast_const())
            .collect();
        // SAFETY: folder and child pidls are alive.
        unsafe { SHOpenFolderAndSelectItems(folder.0, Some(&last), 0)? };
    }
    Ok(())
}

fn joined<'a>(targets: &'a [Target], part: impl Fn(&'a Path) -> &'a std::ffi::OsStr) -> Vec<u16> {
    let mut out = Vec::new();
    for (i, t) in targets.iter().enumerate() {
        if i > 0 {
            out.extend([13, 10]);
        }
        out.extend(part(&t.path).encode_wide());
    }
    out.push(0);
    out
}

/// An open clipboard with a window to own the data.
struct Clipboard {
    temporary: Option<HWND>,
}

impl Clipboard {
    fn open(owner: isize) -> Result<Clipboard, ActionError> {
        // SetClipboardData fails without an owner window, so make a message-only one if needed.
        let temporary = if owner == 0 {
            let class = wide("STATIC");
            // SAFETY: a system window class; destroyed in Drop on this thread.
            Some(unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    PCWSTR(class.as_ptr()),
                    PCWSTR::null(),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )?
            })
        } else {
            None
        };
        let window = temporary.or_else(|| hwnd(owner));
        let mut result = Ok(());
        for _ in 0..20 {
            // SAFETY: plain call; closed by Drop on success.
            result = unsafe { OpenClipboard(window) };
            if result.is_ok() {
                let clipboard = Clipboard { temporary };
                // SAFETY: the clipboard is open.
                unsafe { EmptyClipboard()? };
                return Ok(clipboard);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if let Some(w) = temporary {
            // SAFETY: created above on this thread.
            let _ = unsafe { DestroyWindow(w) };
        }
        Err(result.err().map_or(ActionError::Refused("the clipboard is busy".into()), Into::into))
    }

    fn set(&self, format: u32, bytes: &[u8]) -> Result<(), ActionError> {
        // SAFETY: the block is at least bytes.len() long while locked. The system owns it after a
        // successful SetClipboardData; otherwise it is freed here.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
            let data = GlobalLock(block);
            if data.is_null() {
                let error = windows::core::Error::from_thread();
                let _ = GlobalFree(Some(block));
                return Err(error.into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast(), bytes.len());
            // Returns an error with code 0 when the lock count reaches zero.
            let _ = GlobalUnlock(block);
            if let Err(e) = SetClipboardData(format, Some(HANDLE(block.0))) {
                let _ = GlobalFree(Some(block));
                return Err(e.into());
            }
        }
        Ok(())
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: opened by this value; the temporary window belongs to this thread.
        unsafe {
            let _ = CloseClipboard();
            if let Some(w) = self.temporary {
                let _ = DestroyWindow(w);
            }
        }
    }
}

fn utf16_bytes(text: &[u16]) -> Vec<u8> {
    text.iter().flat_map(|c| c.to_le_bytes()).collect()
}

/// CF_HDROP payload.
pub(super) fn drop_files(paths: &[PathBuf]) -> Vec<u8> {
    let header = DROPFILES {
        pFiles: std::mem::size_of::<DROPFILES>() as u32,
        pt: POINT::default(),
        fNC: false.into(),
        fWide: true.into(),
    };
    let mut names = Vec::new();
    for p in paths {
        names.extend(p.as_os_str().encode_wide());
        names.push(0);
    }
    names.push(0);
    // SAFETY: DROPFILES is a plain packed struct without padding bytes.
    let head = unsafe {
        std::slice::from_raw_parts((&raw const header).cast::<u8>(), std::mem::size_of::<DROPFILES>())
    };
    let mut out = head.to_vec();
    out.extend(utf16_bytes(&names));
    out
}

/// NUL terminated text to CF_UNICODETEXT.
fn set_clipboard_text(text: &[u16], owner: isize) -> Result<(), ActionError> {
    const CF_UNICODETEXT: u32 = 13;
    Clipboard::open(owner)?.set(CF_UNICODETEXT, &utf16_bytes(text))
}

/// Puts plain text on the clipboard.
pub fn copy_text(text: &str, owner_hwnd: isize) -> Result<(), ActionError> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.retain(|&c| c != 0);
    set_clipboard_text(&wide, owner_hwnd)
}

fn set_clipboard_files(paths: &[PathBuf], cut: bool, owner: isize) -> Result<(), ActionError> {
    const CF_HDROP: u32 = 15;
    let name = wide("Preferred DropEffect");
    // SAFETY: NUL terminated.
    let effect_format = unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) };
    let effect: u32 = if cut { 2 } else { 1 };
    let clipboard = Clipboard::open(owner)?;
    clipboard.set(CF_HDROP, &drop_files(paths))?;
    clipboard.set(effect_format, &effect.to_le_bytes())
}

pub(super) fn shell_item(path: &Path) -> windows::core::Result<IShellItem> {
    let w = wide(path);
    // SAFETY: NUL terminated.
    unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }
}

pub(super) fn file_operation(owner: isize) -> windows::core::Result<IFileOperation> {
    // SAFETY: standard COM creation; SetOwnerWindow only stores the handle.
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        if let Some(w) = hwnd(owner) {
            op.SetOwnerWindow(w)?;
        }
        Ok(op)
    }
}

/// Runs the queued operations; a user abort is `Cancelled`.
pub(super) fn perform(op: &IFileOperation) -> Result<(), ActionError> {
    // SAFETY: COM calls on a live object.
    unsafe {
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(ActionError::Cancelled);
        }
    }
    Ok(())
}

pub(super) fn has_recycle_bin(path: &Path) -> bool {
    if is_removable_or_remote(path) {
        return false;
    }
    let Some(root) = path.ancestors().last() else { return false };
    let root = wide(root);
    let mut info =
        SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    // SAFETY: root is NUL terminated and info has its size set.
    unsafe { SHQueryRecycleBinW(PCWSTR(root.as_ptr()), &mut info) }.is_ok()
}

/// To the Recycle Bin, with Windows' own confirmation settings. Never deletes permanently.
fn recycle(paths: &[PathBuf], owner: isize) -> Result<(), ActionError> {
    if let Some(p) = paths.iter().find(|p| !has_recycle_bin(p)) {
        return Err(ActionError::NoRecycleBin(p.clone()));
    }
    let refused = Arc::new(AtomicBool::new(false));
    let sink = recycle_only(refused.clone());
    let op = file_operation(owner)?;
    // SAFETY: COM calls on live objects; the sink outlives PerformOperations.
    unsafe {
        op.SetOperationFlags(FOF_ALLOWUNDO | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE)?;
        for p in paths {
            op.DeleteItem(&shell_item(p)?, &sink)?;
        }
    }
    let done = perform(&op);
    if refused.load(Ordering::Relaxed) {
        return Err(ActionError::NoRecycleBin(paths[0].clone()));
    }
    done
}

fn rename(path: &Path, new_name: &str, owner: isize) -> Result<Outcome, ActionError> {
    valid_name(new_name)?;
    let parent = path.parent().ok_or_else(|| ActionError::Refused("a drive can not be renamed".into()))?;
    let new = parent.join(new_name);
    let old_name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    // A change of letter case only finds the item itself.
    if old_name != new_name.to_lowercase() && std::fs::symlink_metadata(&new).is_ok() {
        return Err(ActionError::Exists(new));
    }
    let name = wide(new_name);
    let op = file_operation(owner)?;
    // SAFETY: COM calls on live objects; name outlives PerformOperations.
    unsafe {
        op.SetOperationFlags(FOF_ALLOWUNDO)?;
        op.RenameItem(&shell_item(path)?, PCWSTR(name.as_ptr()), None)?;
    }
    perform(&op)?;
    Ok(Outcome::Created(vec![new]))
}

pub(super) fn transfer(
    paths: &[PathBuf],
    dir: &Path,
    move_items: bool,
    owner: isize,
    sink: Option<&IFileOperationProgressSink>,
) -> Result<(), ActionError> {
    let folder = shell_item(dir)?;
    let op = file_operation(owner)?;
    // SAFETY: COM calls on live objects. Windows shows its own progress and conflict dialogs.
    unsafe {
        op.SetOperationFlags(FOF_ALLOWUNDO)?;
        for p in paths {
            let item = shell_item(p)?;
            if move_items {
                op.MoveItem(&item, &folder, PCWSTR::null(), sink)?;
            } else {
                op.CopyItem(&item, &folder, PCWSTR::null(), sink)?;
            }
        }
    }
    perform(&op)
}

/// `<name> - Shortcut.lnk` beside the target, numbered if taken.
fn create_shortcut(target: &Path, is_dir: bool) -> Result<PathBuf, ActionError> {
    let parent = target.parent().ok_or_else(|| ActionError::Refused("no parent folder".into()))?;
    let base = if is_dir { target.file_name() } else { target.file_stem() }
        .ok_or_else(|| ActionError::Refused("no file name".into()))?;
    let mut link_path = PathBuf::new();
    for n in 1..100 {
        let mut name = base.to_owned();
        name.push(if n == 1 { " - Shortcut.lnk".to_string() } else { format!(" - Shortcut ({n}).lnk") });
        link_path = parent.join(name);
        if std::fs::symlink_metadata(&link_path).is_err() {
            break;
        }
    }
    if std::fs::symlink_metadata(&link_path).is_ok() {
        return Err(ActionError::Exists(link_path));
    }
    let (file, dir, out) = (wide(target), wide(parent), wide(&link_path));
    // SAFETY: COM calls on a local object with NUL terminated strings.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(file.as_ptr()))?;
        link.SetWorkingDirectory(PCWSTR(dir.as_ptr()))?;
        link.cast::<IPersistFile>()?.Save(PCWSTR(out.as_ptr()), true)?;
    }
    Ok(link_path)
}

/// Program and parameters of the preferred terminal in `dir`.
fn terminal_command(dir: &Path, admin: bool, wt: Option<PathBuf>, system: &Path) -> (PathBuf, Vec<u16>) {
    // `wt.exe` lives in the user's own folder, so it is never the program that gets elevated.
    if let Some(wt) = wt.filter(|_| !admin) {
        // Windows Terminal splits its command line at ';'.
        let dir = std::ffi::OsString::from_wide(
            &dir.as_os_str()
                .encode_wide()
                .flat_map(|c| if c == u16::from(b';') { vec![u16::from(b'\\'), c] } else { vec![c] })
                .collect::<Vec<_>>(),
        );
        return (wt, cmdline::join_args(&[std::ffi::OsString::from("-d"), dir]));
    }
    let powershell = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
    if powershell.is_file() {
        // Elevated processes start in System32, so only then does the folder go on the line.
        let mut params = Vec::new();
        if admin {
            let mut quoted = String::new();
            for c in dir.to_string_lossy().chars() {
                // PowerShell treats typographic quotes like apostrophes.
                if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
                    quoted.push(c);
                }
                quoted.push(c);
            }
            let script = format!("Set-Location -LiteralPath '{quoted}'");
            params = cmdline::join_args(&["-NoExit", "-Command", &script]);
        }
        return (powershell, params);
    }
    let params =
        if admin { format!("/K cd /d \"{}\"", dir.display()).encode_utf16().collect() } else { Vec::new() };
    (system.join("cmd.exe"), params)
}

fn open_in(program: &Path, path: &Path, owner: isize) -> Result<(), ActionError> {
    if !program.is_absolute() || !program.is_file() {
        return Err(ActionError::NotFound(program.into()));
    }
    let mut params = cmdline::join_args(&[path.as_os_str()]);
    params.push(0);
    // Starts in its own folder, so that nothing beside the opened file is loaded by name.
    let dir = program.parent().map(wide);
    let program = wide(program);
    let mut info = execute_info(owner, None, dir.as_deref());
    info.lpFile = PCWSTR(program.as_ptr());
    info.lpParameters = PCWSTR(params.as_ptr());
    // SAFETY: every string is NUL terminated and outlives the call.
    unsafe { ShellExecuteExW(&mut info)? };
    Ok(())
}

fn open_terminal(dir: &Path, admin: bool, owner: isize) -> Result<(), ActionError> {
    let system = system_dir();
    // An app execution alias: exists() would follow it and fail.
    let wt = std::env::var_os("LOCALAPPDATA")
        .map(|l| PathBuf::from(l).join(r"Microsoft\WindowsApps\wt.exe"))
        .filter(|p| std::fs::symlink_metadata(p).is_ok());
    let (program, mut params) = terminal_command(dir, admin, wt, &system);
    params.push(0);
    let (program, dir) = (wide(program), wide(dir));
    let verb = admin.then(|| wide("runas"));
    let mut info = execute_info(owner, verb.as_deref(), Some(&dir));
    info.lpFile = PCWSTR(program.as_ptr());
    info.lpParameters = PCWSTR(params.as_ptr());
    // SAFETY: every string is NUL terminated and outlives the call.
    unsafe { ShellExecuteExW(&mut info)? };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::testutil::TempDir;
    use super::*;

    #[test]
    fn drives_are_opened_without_reading_them() {
        let is = |path: &str| is_drive_in(0b10000, Path::new(path));
        assert!(is(r"E:\") && is(r"e:\"));
        assert!(!is(r"D:\"), "no such drive");
        assert!(!is(r"E:\x") && !is("E:") && !is(r"\\nas\x"));
    }

    #[test]
    fn name_rules() {
        for good in ["a", "a.txt", ".git", "COM10", "console", "a b"] {
            assert!(valid_name(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            ".",
            "..",
            "a.",
            "a ",
            "a\\b",
            "a/b",
            "a:b",
            "a\"b",
            "a\nb",
            "CON",
            "nul.txt",
            "Com1",
            "LPT9 .x",
            "COM¹",
            "com².txt",
            "COM³ .log",
            "LPT¹",
            "lpt².a.b",
            "LPT³",
        ] {
            assert!(valid_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn stale_and_odd_targets_are_refused() {
        let dir = TempDir::new("verify");
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "x").expect("write");
        assert!(!verify(&Target::from(file.clone())).expect("file"));
        assert!(verify(&Target::new(dir.path(), true)).expect("dir"));
        let gone = |t| matches!(execute(&Action::Open, &[t], 0), Err(ActionError::NotFound(_)));
        assert!(gone(Target::from(dir.path().join("missing.txt"))));
        assert!(gone(Target::new(file.clone(), true)));
        // "a.txt " and "a.txt." would silently mean a.txt.
        for odd in ["a.txt ", "a.txt."] {
            let mut p = file.clone().into_os_string();
            p.push(&odd[5..]);
            assert!(matches!(verify(&Target::from(PathBuf::from(p))), Err(ActionError::Refused(_))));
        }
        for p in ["a.txt", r"\\.\PhysicalDrive0", r"C:\x\..\y"] {
            assert!(matches!(verify(&Target::from(PathBuf::from(p))), Err(ActionError::Refused(_))), "{p}");
        }
        assert!(matches!(execute(&Action::Open, &[], 0), Err(ActionError::NoTargets)));
    }

    #[test]
    fn creates_renames_copies_and_links_inside_temp() {
        let dir = TempDir::new("ops");
        let root = [Target::new(dir.path(), true)];
        let run = |a: Action, t: &[Target]| execute(&a, t, 0);
        let sub = dir.path().join("sub");
        let file = dir.path().join("n.txt");
        assert_eq!(
            run(Action::NewFolder { name: "sub".into() }, &root).expect("folder"),
            Outcome::Created(vec![sub.clone()])
        );
        assert_eq!(
            run(Action::NewFile { name: "n.txt".into() }, &root).expect("file"),
            Outcome::Created(vec![file.clone()])
        );
        assert!(matches!(run(Action::NewFile { name: "n.txt".into() }, &root), Err(ActionError::Exists(_))));
        assert!(matches!(
            run(Action::NewFile { name: r"..\x".into() }, &root),
            Err(ActionError::InvalidName(_))
        ));

        let renamed = dir.path().join("renamed.txt");
        let t = [Target::new(file.clone(), false)];
        assert_eq!(
            run(Action::Rename { new_name: "renamed.txt".into() }, &t).expect("rename"),
            Outcome::Created(vec![renamed.clone()])
        );
        assert!(renamed.is_file() && !file.exists());
        let t = [Target::new(renamed.clone(), false)];
        assert!(matches!(run(Action::Rename { new_name: "sub".into() }, &t), Err(ActionError::Exists(_))));

        assert_eq!(run(Action::CopyTo { dir: sub.clone() }, &t).expect("copy"), Outcome::Done);
        assert!(sub.join("renamed.txt").is_file() && renamed.is_file());

        let link = dir.path().join("renamed - Shortcut.lnk");
        assert_eq!(run(Action::CreateShortcut, &t).expect("shortcut"), Outcome::Created(vec![link.clone()]));
        assert!(link.is_file());

        std::fs::remove_file(sub.join("renamed.txt")).expect("remove copy");
        assert_eq!(run(Action::MoveTo { dir: sub.clone() }, &t).expect("move"), Outcome::Done);
        assert!(sub.join("renamed.txt").is_file() && !renamed.exists());
    }

    #[test]
    fn hdrop_layout() {
        let data = drop_files(&[PathBuf::from("a"), PathBuf::from("bc")]);
        assert_eq!(data.len(), 20 + 2 * 6);
        assert_eq!(data[..4], 20u32.to_le_bytes());
        assert_eq!(data[16..20], 1u32.to_le_bytes());
        assert_eq!(data[20..], [b'a', 0, 0, 0, b'b', 0, b'c', 0, 0, 0, 0, 0]);
    }

    #[test]
    fn terminal_choice_and_quoting() {
        let system = system_dir();
        let text = |p: Vec<u16>| String::from_utf16_lossy(&p);
        let (p, a) = terminal_command(Path::new(r"C:\a;calc"), false, Some("wt.exe".into()), &system);
        assert_eq!((p, text(a)), (PathBuf::from("wt.exe"), r"-d C:\a\;calc".to_string()));
        let (p, _) = terminal_command(Path::new(r"C:\a"), true, Some("wt.exe".into()), &system);
        assert!(p.starts_with(&system), "{p:?}");
        let (p, a) = terminal_command(Path::new(r"C:\x'; calc; '"), true, None, &system);
        assert!(p.ends_with("powershell.exe"));
        assert!(text(a).ends_with(r#""Set-Location -LiteralPath 'C:\x''; calc; '''""#));
        let (_, a) = terminal_command(Path::new(r"C:\a"), false, None, &system);
        assert!(a.is_empty());
    }

    #[test]
    fn local_temp_has_a_recycle_bin_and_unc_does_not() {
        assert!(has_recycle_bin(&std::env::temp_dir()));
        assert!(!has_recycle_bin(Path::new(r"\\host\share\f")));
    }

    /// Recycles a temp file; check it appears in the Recycle Bin.
    #[test]
    #[ignore = "changes the Recycle Bin and may show a confirmation"]
    fn recycle_a_temp_file() {
        let dir = TempDir::new("recycle");
        let file = dir.path().join("sf11-recycle-me.txt");
        std::fs::write(&file, "x").expect("write");
        execute(&Action::Recycle, &[Target::new(file.clone(), false)], 0).expect("recycle");
        assert!(!file.exists());
    }

    /// Paste into Explorer afterwards: the file must be copied; then paste into an editor: its path.
    #[test]
    #[ignore = "writes the clipboard"]
    fn clipboard_files_then_text() {
        let dir = TempDir::new("clip");
        let file = dir.path().join("clip.txt");
        std::fs::write(&file, "x").expect("write");
        let t = [Target::new(file, false)];
        for a in [Action::CopyFiles, Action::CutFiles, Action::CopyName, Action::CopyPath] {
            execute(&a, &t, 0).expect("clipboard");
        }
    }

    /// Expect: Notepad or your editor, an elevated prompt, the Open With dialog, Explorer with the
    /// file selected, its property sheet (stays 30 s) and two terminals in the temp folder.
    #[test]
    #[ignore = "shows windows and starts programs"]
    fn ui_actions() {
        let dir = TempDir::new("ui");
        let file = dir.path().join("ui test.txt");
        std::fs::write(&file, "x").expect("write");
        let t = [Target::new(file, false)];
        for a in [
            Action::Open,
            Action::OpenAsAdmin,
            Action::OpenWith,
            Action::Reveal,
            Action::Properties,
            Action::OpenTerminal,
            Action::OpenTerminalAdmin,
        ] {
            println!("{a:?}: {:?}", execute(&a, &t, 0));
        }
        std::thread::sleep(std::time::Duration::from_secs(30));
    }
}
