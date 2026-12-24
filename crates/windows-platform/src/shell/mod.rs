//! Shell actions, installed apps, icons, context menu, previews. Owner: SF-11.
//!
//! Every function here may block: call from worker threads only. Functions that use COM take a
//! [`ComGuard`] themselves.
pub mod actions;
pub mod apps;
pub mod cmdline;
pub mod commands;
pub mod context_menu;
pub mod icons;
pub mod pick;
pub mod preview;
pub mod recent;
mod recycle_sink;

use std::ffi::{OsStr, OsString};
use std::marker::PhantomData;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, Prefix};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{ILFree, SHParseDisplayName};

const ATTR_OFFLINE: u32 = 0x1000;
const ATTR_RECALL_ON_OPEN: u32 = 0x4_0000;
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_REMOTE: u32 = 4;

/// Initialises COM (single threaded apartment) for the current thread while alive.
pub struct ComGuard {
    owned: bool,
    // Must be dropped on the thread that created it.
    _not_send: PhantomData<*const ()>,
}

impl ComGuard {
    pub fn new() -> Self {
        // SAFETY: balanced by CoUninitialize in Drop only when this call succeeded.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        ComGuard { owned: hr.is_ok(), _not_send: PhantomData }
    }
}

impl Default for ComGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: pairs with the successful CoInitializeEx on this thread.
            unsafe { CoUninitialize() }
        }
    }
}

/// 0 means no owner window.
pub(crate) fn hwnd(raw: crate::events::RawHwnd) -> Option<HWND> {
    (raw != 0).then_some(HWND(raw as *mut _))
}

/// NUL terminated UTF-16.
pub(crate) fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Text up to the first NUL.
pub(crate) fn from_wide(s: &[u16]) -> OsString {
    let len = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    OsString::from_wide(&s[..len])
}

/// Copies and frees a string allocated by the shell with CoTaskMemAlloc.
pub(crate) fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: p is a NUL terminated string from the shell, owned by us and freed exactly once.
    unsafe {
        let s = String::from_utf16_lossy(p.as_wide());
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Owned absolute item id list.
pub(crate) struct Pidl(pub *mut ITEMIDLIST);

impl Pidl {
    pub fn parse(name: impl AsRef<OsStr>) -> windows::core::Result<Pidl> {
        let w = wide(name);
        let mut p = std::ptr::null_mut();
        // SAFETY: w is NUL terminated and outlives the call; p receives an owned pidl.
        unsafe { SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut p, 0, None)? };
        Ok(Pidl(p))
    }
}

impl Drop for Pidl {
    fn drop(&mut self) {
        // SAFETY: the pidl came from the shell and is freed once; ILFree accepts null.
        unsafe { ILFree(Some(self.0)) }
    }
}

pub(crate) fn drive_type(path: &Path) -> Option<u32> {
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                let root = [d as u16, b':' as u16, b'\\' as u16, 0];
                // SAFETY: root is NUL terminated. No network traffic: reads the drive table only.
                Some(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) })
            }
            _ => None,
        },
        _ => None,
    }
}

/// UNC, device paths, mapped drives and anything that has no drive letter. Decided without
/// touching the network.
pub(crate) fn is_remote(path: &Path) -> bool {
    drive_type(path).is_none_or(|t| t == DRIVE_REMOTE)
}

pub(crate) fn is_removable_or_remote(path: &Path) -> bool {
    drive_type(path).is_none_or(|t| t == DRIVE_REMOTE || t == DRIVE_REMOVABLE)
}

pub(crate) fn is_offline_attributes(attributes: u32) -> bool {
    attributes & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0
}

/// True when reading the file's content could use the network: remote, cloud placeholder, a link
/// that leads to one of those, or not inspectable.
pub(crate) fn needs_network(path: &Path) -> bool {
    let mut current = path.to_path_buf();
    for _ in 0..8 {
        if is_remote(&current) {
            return true;
        }
        let Ok(meta) = std::fs::symlink_metadata(&current) else { return true };
        if is_offline_attributes(meta.file_attributes()) {
            return true;
        }
        if !meta.file_type().is_symlink() {
            return false;
        }
        let Ok(target) = std::fs::read_link(&current) else { return true };
        current = match current.parent() {
            Some(parent) => parent.join(target),
            None => target,
        };
    }
    true
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::{Path, PathBuf};

    /// A folder under the temp directory, removed on drop.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new(tag: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!("swiftfind-sf11-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("temp dir");
            TempDir(dir)
        }
        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
