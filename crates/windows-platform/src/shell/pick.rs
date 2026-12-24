//! The Windows pickers for a folder, a file to read and a file to write. They block until the user
//! is done, so call them from a worker thread.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, FileSaveDialog, IFileDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};

use super::{hwnd, wide, ComGuard};
use crate::events::RawHwnd;

/// `("Settings", "json")`: the files of one kind.
pub type Kind<'a> = (&'a str, &'a str);

/// `None`: the user closed the dialog.
pub fn folder(owner: RawHwnd) -> windows::core::Result<Option<PathBuf>> {
    show(&FileOpenDialog, owner, true, None, "")
}

pub fn open_file(owner: RawHwnd, kind: Kind) -> windows::core::Result<Option<PathBuf>> {
    show(&FileOpenDialog, owner, false, Some(kind), "")
}

pub fn save_file(owner: RawHwnd, name: &str, kind: Kind) -> windows::core::Result<Option<PathBuf>> {
    show(&FileSaveDialog, owner, false, Some(kind), name)
}

fn show(
    class: &GUID,
    owner: RawHwnd,
    folders: bool,
    kind: Option<Kind>,
    name: &str,
) -> windows::core::Result<Option<PathBuf>> {
    let _com = ComGuard::new();
    // SAFETY: a shell class in this process; released when `dialog` is dropped, before `_com`.
    let dialog: IFileDialog = unsafe { CoCreateInstance(class, None, CLSCTX_INPROC_SERVER)? };
    let extra = if folders { FOS_PICKFOLDERS } else { Default::default() };
    // SAFETY: plain calls on a live dialog.
    unsafe { dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | extra)? };
    if let Some((label, extension)) = kind {
        let (label, pattern) = (wide(label), wide(format!("*.{extension}")));
        let extension = wide(extension);
        let filter =
            [COMDLG_FILTERSPEC { pszName: PCWSTR(label.as_ptr()), pszSpec: PCWSTR(pattern.as_ptr()) }];
        // SAFETY: the strings are NUL terminated and outlive the calls, which copy them.
        unsafe {
            dialog.SetFileTypes(&filter)?;
            dialog.SetDefaultExtension(PCWSTR(extension.as_ptr()))?;
        }
    }
    if !name.is_empty() {
        let name = wide(name);
        // SAFETY: NUL terminated, copied by the call.
        unsafe { dialog.SetFileName(PCWSTR(name.as_ptr()))? };
    }
    // SAFETY: a stale owner only makes the call fail.
    if let Err(e) = unsafe { dialog.Show(hwnd(owner)) } {
        return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(None) } else { Err(e) };
    }
    // SAFETY: the string is allocated by the shell, read while valid and freed once.
    unsafe {
        let text = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(text.as_wide()));
        CoTaskMemFree(Some(text.0 as *const _));
        Ok(Some(path))
    }
}
