//! Mounted drives and custom folder roots.
//!
//! `VolumeInfo::key` is FNV-1a 64 over the UTF-8 bytes of the case folded (`search_core::text::fold`)
//! volume GUID path, `\\?\volume{...}\`. Drives without one (mapped shares, `subst`) and custom
//! folders hash their folded root (`x:`, `\\nas\media`) instead. Changing this orphans snapshots.
use std::ffi::c_void;
use std::io;
use std::os::windows::io::OwnedHandle;

use index_engine::provider::{VolumeInfo, SYNTHETIC_ID};
use search_core::text::fold;
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFileInformationByHandle, GetLogicalDrives, GetVolumeInformationByHandleW,
    GetVolumeInformationW, GetVolumeNameForVolumeMountPointW, BY_HANDLE_FILE_INFORMATION,
};

use super::filter::{fnv1a, FNV_SEED};
use super::nt;

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_RAMDISK: u32 = 6;

fn key_of(path: &str) -> u64 {
    fnv1a(FNV_SEED, fold(path).as_bytes())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn drive_type(root_slash: &str) -> u32 {
    let w = wide(root_slash);
    // SAFETY: NUL terminated and alive for the call.
    unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) }
}

/// Keeps "insert a disk" dialogs away from this thread until dropped.
struct QuietErrors(u32);

#[link(name = "kernel32")]
extern "system" {
    fn SetThreadErrorMode(mode: u32, old: *mut u32) -> i32;
}

impl QuietErrors {
    fn new() -> Self {
        const SEM_FAILCRITICALERRORS: u32 = 1;
        let mut old = 0;
        // SAFETY: writes the previous mode into a local.
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut old) };
        QuietErrors(old)
    }
}

impl Drop for QuietErrors {
    fn drop(&mut self) {
        // SAFETY: a null out pointer is allowed.
        unsafe { SetThreadErrorMode(self.0, std::ptr::null_mut::<c_void>().cast()) };
    }
}

/// The file id of an open directory, or a synthetic one if the file system has none.
fn file_id(dir: &OwnedHandle, key: u64) -> u64 {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: valid handle and out structure.
    let ok = unsafe { GetFileInformationByHandle(nt::handle(dir), &mut info) };
    let id = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    if ok.is_err() || id == 0 || id == u64::MAX {
        key | SYNTHETIC_ID
    } else {
        id
    }
}

fn open_root(root: &str) -> io::Result<OwnedHandle> {
    nt::open_path(&nt::verbatim(root, &[]), nt::READ_ATTRIBUTES, nt::BACKUP_SEMANTICS)
}

fn drive(letter: char) -> Option<VolumeInfo> {
    let root = format!("{letter}:");
    let slash = format!("{letter}:\\");
    let kind = drive_type(&slash);
    if !matches!(kind, DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_REMOTE | DRIVE_RAMDISK) {
        return None;
    }
    let w = wide(&slash);
    let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
    // SAFETY: NUL terminated path and buffers passed with their lengths.
    unsafe { GetVolumeInformationW(PCWSTR(w.as_ptr()), Some(&mut label), None, None, None, Some(&mut fs)) }
        .ok()?;
    let mut guid = [0u16; 64];
    // SAFETY: as above.
    let named = unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(w.as_ptr()), &mut guid) };
    let key = match named {
        Ok(()) => key_of(&from_wide(&guid)),
        Err(_) => key_of(&root),
    };
    let dir = open_root(&root).ok()?;
    Some(VolumeInfo {
        key,
        root_id: file_id(&dir, key),
        root,
        label: from_wide(&label),
        file_system: from_wide(&fs),
        removable: kind == DRIVE_REMOVABLE,
        network: kind == DRIVE_REMOTE,
    })
}

/// Every drive letter with a readable file system. CD-ROMs and empty readers are left out.
pub fn list_volumes() -> Vec<VolumeInfo> {
    let _quiet = QuietErrors::new();
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).filter_map(|i| drive(char::from(b'A' + i))).collect()
}

/// `E:/Shared/` and `\\?\UNC\nas\media` become `E:\Shared` and `\\nas\media`.
fn normalize(path: &str) -> io::Result<String> {
    let p = path.replace('/', "\\");
    let p = if let Some(unc) = p.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        p.strip_prefix(r"\\?\").unwrap_or(&p).to_owned()
    };
    let p = p.trim_end_matches('\\');
    let b = p.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    let absolute = (drive && (b.len() == 2 || b[2] == b'\\'))
        || p.strip_prefix(r"\\").is_some_and(|r| r.contains('\\') && !r.starts_with(['?', '.']));
    if !absolute || p.split('\\').any(|c| c == "." || c == "..") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not an absolute folder path"));
    }
    Ok(p.to_owned())
}

/// A custom root: any absolute local or UNC folder.
pub fn folder_root(path: &str) -> io::Result<VolumeInfo> {
    let root = normalize(path)?;
    let _quiet = QuietErrors::new();
    let dir = open_root(&root)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: valid handle and out structure.
    unsafe { GetFileInformationByHandle(nt::handle(&dir), &mut info) }.map_err(nt::win_error)?;
    if info.dwFileAttributes & nt::ATTR_DIRECTORY == 0 {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, "not a folder"));
    }
    let mut fs = [0u16; 261];
    // SAFETY: valid handle; the buffer is passed with its length. A failure leaves it empty.
    let _ = unsafe { GetVolumeInformationByHandleW(nt::handle(&dir), None, None, None, None, Some(&mut fs)) };
    let kind = if root.starts_with(r"\\") { DRIVE_REMOTE } else { drive_type(&format!("{}\\", &root[..2])) };
    let key = key_of(&root);
    Ok(VolumeInfo {
        key,
        root_id: file_id(&dir, key),
        label: root.rsplit('\\').next().unwrap_or(&root).to_owned(),
        file_system: from_wide(&fs),
        removable: kind == DRIVE_REMOVABLE,
        network: kind == DRIVE_REMOTE,
        root,
    })
}

#[cfg(test)]
pub(super) fn normalized(path: &str) -> Option<String> {
    normalize(path).ok()
}
