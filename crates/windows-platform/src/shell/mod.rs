//! Shell actions, installed apps, icons, context menu, previews. Owner: SF-11.
//!
//! Every function here may block: call from worker threads only. Functions that use COM take a
//! [`ComGuard`] themselves.
pub mod actions;
pub mod apps;
pub mod batch;
pub mod cmdline;
pub mod commands;
pub mod content;
pub mod context_menu;
pub mod drag;
mod drag_label;
pub mod editor;
pub mod icons;
pub mod pick;
pub mod preview;
pub mod recent;
pub mod remove;
mod sink;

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

/// The same for a path, which may have characters that are no text.
///
/// # Safety
/// `p` is a NUL terminated string from the shell, owned by the caller and not used again.
pub(crate) unsafe fn take_path(p: PWSTR) -> std::path::PathBuf {
    // SAFETY: see above.
    unsafe {
        let path = OsString::from_wide(p.as_wide()).into();
        CoTaskMemFree(Some(p.0 as *const _));
        path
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
            // A volume without a letter, as links to volumes mounted in a folder name it.
            Prefix::Verbatim(v) if is_volume_name(v) => {
                let mut root: Vec<u16> = OsStr::new(r"\\?\").encode_wide().chain(v.encode_wide()).collect();
                root.extend([b'\\' as u16, 0]);
                // SAFETY: as above.
                Some(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) })
            }
            _ => None,
        },
        _ => None,
    }
}

/// `Volume{01234567-89ab-cdef-0123-456789abcdef}`.
fn is_volume_name(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|n| n.strip_prefix("Volume{"))
        .and_then(|n| n.strip_suffix('}'))
        .is_some_and(|id| id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
}

/// UNC, device paths, mapped drives and anything that is not on a drive or volume. Decided without
/// touching the network.
pub fn is_remote(path: &Path) -> bool {
    drive_type(path).is_none_or(|t| t == DRIVE_REMOTE)
}

pub(crate) fn is_removable_or_remote(path: &Path) -> bool {
    drive_type(path).is_none_or(|t| t == DRIVE_REMOTE || t == DRIVE_REMOVABLE)
}

pub(crate) fn is_offline_attributes(attributes: u32) -> bool {
    attributes & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0
}

/// Where opening a path leads, found without leaving this computer.
#[derive(Debug)]
pub(crate) enum Reach {
    /// A local file or folder, links followed.
    Here(std::fs::Metadata),
    /// A cloud item whose content is not here. The metadata is that of the item itself, and absent
    /// when a folder on the way is not here either.
    Cloud(Option<std::fs::Metadata>),
    /// Remote, a device, an unknown drive, a link to one of those, or a name Windows would change.
    Away,
    /// Nothing there, or not inspectable.
    Missing,
}

/// Walks `path` one component at a time, so that no link is followed before its target was checked.
/// `expands` is for callers that hand the text to the icon functions, which expand `%NAME%` and cut
/// names of `MAX_PATH` and more, so that another file would be opened.
pub(crate) fn reach(path: &Path, expands: bool) -> Reach {
    walk(path, expands, 0)
}

fn too_long(path: &Path) -> bool {
    // MAX_PATH, 260, counts the final NUL.
    path.as_os_str().encode_wide().count() >= 259
}

fn walk(path: &Path, expands: bool, depth: u32) -> Reach {
    // 0 is an unknown drive, 1 a letter with nothing behind it.
    let local = drive_type(path).is_some_and(|t| t > 1 && t != DRIVE_REMOTE);
    if depth > 8
        || !path.is_absolute()
        || !local
        || (expands && (path.as_os_str().encode_wide().any(|c| c == u16::from(b'%')) || too_long(path)))
    {
        return Reach::Away;
    }
    // `.` and `..` go first: Windows removes them from the text before it follows any link.
    let mut parts: Vec<Component> = Vec::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(parts.last(), Some(Component::Normal(_))) {
                    parts.pop();
                }
            }
            // Windows trims these from the end of a path but not from the middle, so the name
            // checked here would not be the one opened later.
            Component::Normal(n) if matches!(n.encode_wide().last(), Some(0x20 | 0x2E)) => {
                return Reach::Away;
            }
            _ => parts.push(part),
        }
    }
    let mut current = std::path::PathBuf::new();
    let mut last = None;
    for (i, part) in parts.iter().enumerate() {
        current.push(part);
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&current) else { return Reach::Missing };
        if is_offline_attributes(meta.file_attributes()) {
            return Reach::Cloud((i + 1 == parts.len()).then_some(meta));
        }
        if meta.file_type().is_symlink() {
            let (Some(parent), Ok(link)) = (current.parent(), std::fs::read_link(&current)) else {
                return Reach::Away;
            };
            let mut target = parent.join(link);
            target.extend(&parts[i + 1..]);
            return walk(&target, expands, depth + 1);
        }
        last = Some(meta);
    }
    last.map_or(Reach::Missing, Reach::Here)
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::{Path, PathBuf};

    /// A folder under the temp directory, removed on drop.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new(tag: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!("fynder-sf11-{}-{tag}", std::process::id()));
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

    /// A drive letter with nothing behind it: stands for "somewhere else" without any network.
    pub fn unassigned_drive() -> Option<char> {
        ('D'..='Z').rev().find(|d| super::drive_type(Path::new(&format!(r"{d}:\x"))) == Some(1))
    }

    /// A folder link any user may create. The target is only stored, never opened.
    pub fn junction(at: &Path, target: &Path) {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        const BACKUP_SEMANTICS_AND_OPEN_REPARSE_POINT: u32 = 0x0220_0000;
        const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
        const MOUNT_POINT: u32 = 0xA000_0003;

        std::fs::create_dir(at).expect("junction folder");
        let print: Vec<u16> = target.as_os_str().encode_wide().collect();
        let substitute: Vec<u16> = r"\??\".encode_utf16().chain(print.iter().copied()).collect();
        let (s, p) = (substitute.len() as u16 * 2, print.len() as u16 * 2);
        let mut data = MOUNT_POINT.to_le_bytes().to_vec();
        // Data length, reserved, then offset and length of both names.
        for v in [8 + s + 2 + p + 2, 0, 0, s, s + 2, p] {
            data.extend(v.to_le_bytes());
        }
        for c in substitute.iter().chain(&[0]).chain(&print).chain(&[0]) {
            data.extend(c.to_le_bytes());
        }
        let folder = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(BACKUP_SEMANTICS_AND_OPEN_REPARSE_POINT)
            .open(at)
            .expect("open folder");
        // SAFETY: the handle is open and the input buffer has the length passed.
        unsafe {
            windows::Win32::System::IO::DeviceIoControl(
                windows::Win32::Foundation::HANDLE(folder.as_raw_handle()),
                FSCTL_SET_REPARSE_POINT,
                Some(data.as_ptr().cast()),
                data.len() as u32,
                None,
                0,
                None,
                None,
            )
        }
        .expect("set junction");
    }

    /// False when Windows does not let this user create symbolic links.
    pub fn file_link(at: &Path, target: &Path) -> bool {
        std::os::windows::fs::symlink_file(target, at)
            .map_err(|e| println!("skipped, no symbolic links: {e}"))
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_without_a_letter_are_on_this_computer() {
        let system = std::env::var("SystemDrive").expect("SystemDrive") + "\\";
        let root = wide(&system);
        let mut name = [0u16; 64];
        // SAFETY: NUL terminated root and a buffer of the length the function asks for.
        unsafe {
            windows::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW(
                PCWSTR(root.as_ptr()),
                &mut name,
            )
        }
        .expect("volume name");
        let end = name.iter().position(|&c| c == 0).expect("NUL");
        let volume = String::from_utf16_lossy(&name[..end]);
        let windows = Path::new(&volume).join("Windows");
        assert!(!is_remote(&windows), "{volume}");
        assert!(matches!(reach(&windows, true), Reach::Here(_)), "{volume}");
        for other in [
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\x",
            r"\\?\Volume{..\..}\x",
            r"\\?\GLOBALROOT\Device\Mup\host\x",
            r"\\?\UNC\host.invalid\s",
        ] {
            assert!(matches!(reach(Path::new(other), false), Reach::Away), "{other}");
        }
    }
}
