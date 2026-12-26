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
    GetDiskFreeSpaceExW, GetDriveTypeW, GetFileInformationByHandle, GetLogicalDrives,
    GetVolumeInformationByHandleW, GetVolumeInformationW, GetVolumeNameForVolumeMountPointW,
    BY_HANDLE_FILE_INFORMATION,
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

/// A mapped share from its letter alone. A dead server answers after many seconds, so it is first
/// asked when the volume is scanned. Mapped drives have no volume GUID and thus had this key before;
/// the root id is made up, and is what the scan reports as the parent of the top entries.
fn remote_drive(root: String) -> VolumeInfo {
    let key = key_of(&root);
    VolumeInfo {
        key,
        root_id: key | SYNTHETIC_ID,
        root,
        label: String::new(),
        file_system: String::new(),
        removable: false,
        network: true,
    }
}

fn drive(letter: char) -> Option<VolumeInfo> {
    let root = format!("{letter}:");
    let slash = format!("{letter}:\\");
    let kind = drive_type(&slash);
    if !matches!(kind, DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_REMOTE | DRIVE_RAMDISK) {
        return None;
    }
    if kind == DRIVE_REMOTE {
        return Some(remote_drive(root));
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
        network: false,
    })
}

/// Every drive letter with a readable file system. CD-ROMs and empty readers are left out. Network
/// drives are listed without asking the server: no label or file system, and it may be away.
pub fn list_volumes() -> Vec<VolumeInfo> {
    let _quiet = QuietErrors::new();
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).filter_map(|i| drive(char::from(b'A' + i))).collect()
}

/// Whether `X:` is a built-in disk, also one that can not be read, such as a locked one.
pub fn is_fixed_drive(root: &str) -> bool {
    drive_type(&format!("{root}\\")) == DRIVE_FIXED
}

/// Free and total bytes of a drive (`X:`). Blocks for as long as the disk or the server needs, which can
/// be many seconds.
pub fn free_space(root: &str) -> Option<(u64, u64)> {
    let _quiet = QuietErrors::new();
    let path = wide(&format!("{root}\\"));
    let (mut free, mut total) = (0, 0);
    // SAFETY: NUL terminated and alive for the call, which writes into locals.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), Some(&mut total), None) }.ok()?;
    (total > 0).then_some((free, total))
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

/// The key that [`folder_root`] gives this folder, without a look at the disk.
pub fn folder_key(path: &str) -> Option<u64> {
    normalize(path).ok().map(|root| key_of(&root))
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

#[cfg(test)]
mod tests {
    use super::super::provider::WalkProvider;
    use super::*;
    use index_engine::provider::{EntrySink, Exclusions, Provider, RawEntry};
    use search_core::CancelToken;

    #[test]
    fn the_system_drive_is_fixed_and_has_a_size() {
        let root = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let (free, total) = free_space(&root).expect("the system drive answers");
        assert!(free <= total && total > 0);
        assert!(is_fixed_drive(&root));
        assert_eq!(free_space("?:"), None);
        assert!(!is_fixed_drive("?:"));
    }

    #[test]
    fn network_drives_have_stable_distinct_keys() {
        let all: Vec<VolumeInfo> =
            (b'A'..=b'Z').map(|l| remote_drive(format!("{}:", char::from(l)))).collect();
        for v in &all {
            assert!(v.network && v.is_drive() && v.root_id == v.key | SYNTHETIC_ID);
            // the key such a drive had when it was still queried
            assert_eq!(v.key, key_of(&v.root.to_lowercase()));
        }
        let mut keys: Vec<_> = all.iter().map(|v| v.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 26);
        for v in list_volumes().iter().filter(|v| v.network) {
            assert_eq!(*v, remote_drive(v.root.clone()));
        }
    }

    /// A local folder that is described the way a network drive is.
    #[test]
    fn a_scan_works_with_a_made_up_root_id() {
        #[derive(Default)]
        struct Seen(Vec<(u64, u64, String)>);
        impl EntrySink for Seen {
            fn push(&mut self, e: RawEntry<'_>) {
                self.0.push((e.id, e.parent, String::from_utf16_lossy(e.name)));
            }
        }
        let top = std::env::temp_dir().join(format!("fynder-volumes-{}", std::process::id()));
        std::fs::create_dir_all(top.join("sub")).unwrap();
        std::fs::write(top.join(r"sub\file"), b"x").unwrap();
        let root = folder_root(&top.to_string_lossy()).unwrap().root;
        let mut provider = WalkProvider::new(remote_drive(root), Exclusions::default());
        let root_id = provider.info().root_id;
        let mut seen = Seen::default();
        let outcome = provider.scan(&mut seen, &|_| {}, &CancelToken::never());
        drop(provider);
        std::fs::remove_dir_all(&top).unwrap();
        assert!(outcome.unwrap().complete);
        let find = |name: &str| seen.0.iter().find(|e| e.2 == name).unwrap();
        assert_eq!(find("sub").1, root_id);
        assert_eq!(find("file").1, find("sub").0);
    }
}
