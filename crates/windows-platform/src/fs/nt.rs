//! The few Win32 and NT calls that the walk and the watcher share.
use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use search_core::flags;
use windows::core::PCWSTR;
use windows::Wdk::Storage::FileSystem::{
    FileFullDirectoryInformation, FileIdFullDirectoryInformation, NtQueryDirectoryFile,
};
use windows::Win32::Foundation::{HANDLE, UNICODE_STRING};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::IO::IO_STATUS_BLOCK;

pub const LIST_DIRECTORY: u32 = 0x1;
pub const READ_ATTRIBUTES: u32 = 0x80;
const SYNCHRONIZE: u32 = 0x0010_0000;

pub const BACKUP_SEMANTICS: u32 = 0x0200_0000;
pub const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
pub const OPEN_NO_RECALL: u32 = 0x0010_0000;
pub const OVERLAPPED_IO: u32 = 0x4000_0000;

pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;
pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_REPARSE: u32 = 0x400;
/// OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS.
const ATTR_NOT_LOCAL: u32 = 0x1000 | 0x4_0000 | 0x40_0000;

// NtOpenFile create options.
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_OPEN_NO_RECALL: u32 = 0x0040_0000;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

pub const STATUS_ACCESS_DENIED: i32 = 0xC000_0022_u32 as i32;
const STATUS_NO_MORE_FILES: i32 = 0x8000_0006_u32 as i32;
const STATUS_NO_SUCH_FILE: i32 = 0xC000_000F_u32 as i32;

/// The volume or share itself is failing, so a walk that sees this is not complete. What one damaged
/// or closed folder gives (data and CRC errors, access denied) is not here: it must not keep every
/// walk of its volume from completing.
pub fn is_device_gone(status: i32) -> bool {
    matches!(
        status as u32,
        0x8000_0010 // DEVICE_OFF_LINE
            | 0xC000_000E // NO_SUCH_DEVICE
            | 0xC000_0013 // NO_MEDIA_IN_DEVICE
            | 0xC000_009D // DEVICE_NOT_CONNECTED
            | 0xC000_00A3 // DEVICE_NOT_READY
            | 0xC000_00B5 // IO_TIMEOUT
            | 0xC000_00BC // REMOTE_NOT_LISTENING
            | 0xC000_00BE // BAD_NETWORK_PATH
            | 0xC000_00BF // NETWORK_BUSY
            | 0xC000_00C0 // DEVICE_DOES_NOT_EXIST
            | 0xC000_00C4 // UNEXPECTED_NETWORK_ERROR
            | 0xC000_00C9 // NETWORK_NAME_DELETED
            | 0xC000_00CC // BAD_NETWORK_NAME
            | 0xC000_0185 // IO_DEVICE_ERROR
            | 0xC000_0203 // USER_SESSION_DELETED
            | 0xC000_020C // CONNECTION_DISCONNECTED
            | 0xC000_020D // CONNECTION_RESET
            | 0xC000_023C // NETWORK_UNREACHABLE
            | 0xC000_023D // HOST_UNREACHABLE
            | 0xC000_0241 // CONNECTION_ABORTED
            | 0xC000_026E // VOLUME_DISMOUNTED
            | 0xC000_02B6 // DEVICE_REMOVED
            | 0xC000_035C // NETWORK_SESSION_EXPIRED
    )
}

/// Gone between being listed and being opened.
pub fn is_vanished(status: i32) -> bool {
    matches!(status as u32, 0xC000_0034 | 0xC000_003A | 0xC000_0056)
}

pub fn win_error(e: windows::core::Error) -> io::Error {
    let hr = e.code().0 as u32;
    if hr & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((hr & 0xFFFF) as i32)
    } else {
        io::Error::other(e.message())
    }
}

pub fn handle(h: &OwnedHandle) -> HANDLE {
    HANDLE(h.as_raw_handle())
}

/// NUL terminated `\\?\` form of `root` (`C:`, `E:\x`, `\\nas\share`) plus `relative`.
/// A bare drive gets its trailing backslash.
pub fn verbatim(root: &str, relative: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::with_capacity(root.len() + relative.len() + 10);
    if let Some(unc) = root.strip_prefix(r"\\") {
        out.extend(r"\\?\UNC\".encode_utf16());
        out.extend(unc.encode_utf16());
    } else {
        out.extend(r"\\?\".encode_utf16());
        out.extend(root.encode_utf16());
    }
    out.push(u16::from(b'\\'));
    out.extend_from_slice(relative);
    out.push(0);
    out
}

/// `path` must be NUL terminated.
pub fn open_path(path: &[u16], access: u32, attributes: u32) -> io::Result<OwnedHandle> {
    debug_assert_eq!(path.last(), Some(&0));
    // SAFETY: `path` is NUL terminated and outlives the call.
    let h = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(attributes),
            None,
        )
    }
    .map_err(win_error)?;
    // SAFETY: a fresh, valid handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(h.0) })
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root: *mut c_void,
    name: *const UNICODE_STRING,
    attributes: u32,
    security_descriptor: *const c_void,
    security_qos: *const c_void,
}

// Declared here: the `windows` binding needs the `Wdk_Foundation` feature.
#[link(name = "ntdll")]
extern "system" {
    fn NtOpenFile(
        handle: *mut *mut c_void,
        access: u32,
        attributes: *const ObjectAttributes,
        io_status: *mut IO_STATUS_BLOCK,
        share: u32,
        options: u32,
    ) -> i32;
}

/// Opens a child directory for listing, relative to its parent's handle: no path parsing, no Win32
/// name normalisation and no length limit. `follow` is for cloud folders, whose reparse point the
/// filter driver has to see.
pub fn open_child(parent: &OwnedHandle, name: &[u16], follow: bool) -> Result<OwnedHandle, i32> {
    let bytes = u16::try_from(name.len() * 2).map_err(|_| STATUS_NO_SUCH_FILE)?;
    let name = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: windows::core::PWSTR(name.as_ptr().cast_mut()),
    };
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root: parent.as_raw_handle(),
        name: &name,
        attributes: 0x40, // OBJ_CASE_INSENSITIVE
        security_descriptor: std::ptr::null(),
        security_qos: std::ptr::null(),
    };
    // Not FILE_DIRECTORY_FILE: the kernel refuses it together with NO_RECALL.
    let mut options = FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_NO_RECALL;
    if !follow {
        options |= FILE_OPEN_REPARSE_POINT;
    }
    let mut io_status = IO_STATUS_BLOCK::default();
    let mut h = std::ptr::null_mut();
    // SAFETY: all pointers refer to locals that outlive this synchronous call; `name` is only read.
    let status = unsafe {
        NtOpenFile(
            &mut h,
            LIST_DIRECTORY | SYNCHRONIZE,
            &attributes,
            &mut io_status,
            7, // share read, write, delete
            options,
        )
    };
    if status < 0 {
        return Err(status);
    }
    // SAFETY: on success `h` is a fresh handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}

/// How a directory is listed. Production uses `IdFull` and falls back to `Full` where the file
/// system can not report ids; the others exist to be measured against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Class {
    IdFull,
    Full,
    #[cfg(test)]
    Win32IdBoth,
    #[cfg(test)]
    Win32IdExtd,
    #[cfg(test)]
    Win32Full,
    #[cfg(test)]
    IdFullEx,
}

/// One directory record.
pub struct Info<'a> {
    pub name: &'a [u16],
    /// 0 when the file system gives none.
    pub id: u64,
    pub attributes: u32,
    pub reparse_tag: u32,
    pub size: u64,
    /// FILETIME.
    pub modified: i64,
}

/// Record layout: offsets of the file name and, if present, of the 64 bit file id and of a
/// separate reparse tag (otherwise the EaSize field carries the tag).
fn layout(class: Class) -> (usize, Option<usize>, usize) {
    match class {
        Class::IdFull => (80, Some(72), 64),
        Class::Full => (68, None, 64),
        #[cfg(test)]
        Class::IdFullEx => (80, Some(72), 64),
        #[cfg(test)]
        Class::Win32IdBoth => (104, Some(96), 64),
        #[cfg(test)]
        Class::Win32IdExtd => (88, Some(72), 68),
        #[cfg(test)]
        Class::Win32Full => (68, None, 64),
    }
}

/// One call. `Ok(false)` at the end of the listing.
fn fill(dir: &OwnedHandle, class: Class, buf: &mut [u64]) -> Result<bool, i32> {
    let len = size_of_val(buf) as u32;
    let data = buf.as_mut_ptr().cast::<c_void>();
    let mut io_status = IO_STATUS_BLOCK::default();
    let nt_class = match class {
        Class::IdFull => FileIdFullDirectoryInformation,
        Class::Full => FileFullDirectoryInformation,
        #[cfg(test)]
        _ => return super::tests::fill_variant(handle(dir), class, data, len),
    };
    // SAFETY: the handle is synchronous, so the kernel is done with `io_status` and the `len` bytes
    // at `data` when the call returns.
    let status = unsafe {
        NtQueryDirectoryFile(handle(dir), None, None, None, &mut io_status, data, len, nt_class, 0, None, 0)
    };
    finish(status.0)
}

pub(super) fn finish(status: i32) -> Result<bool, i32> {
    match status {
        STATUS_NO_MORE_FILES | STATUS_NO_SUCH_FILE => Ok(false),
        s if s < 0 => Err(s),
        _ => Ok(true),
    }
}

/// Lists an open directory, `.` and `..` left out. `class` is downgraded to `Full` once if the file
/// system rejects ids. `each` is called per record, `keep_going` per buffer.
pub fn list(
    dir: &OwnedHandle,
    class: &mut Class,
    buf: &mut [u64],
    keep_going: impl Fn() -> bool,
    mut each: impl FnMut(Info<'_>),
) -> Result<(), i32> {
    let mut first = true;
    loop {
        match fill(dir, *class, buf) {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            // INVALID_INFO_CLASS, NOT_SUPPORTED, INVALID_PARAMETER, INVALID_DEVICE_REQUEST
            Err(s)
                if first
                    && *class == Class::IdFull
                    && matches!(s as u32, 0xC000_0003 | 0xC000_00BB | 0xC000_000D | 0xC000_0010) =>
            {
                *class = Class::Full;
                continue;
            }
            Err(s) => return Err(s),
        }
        first = false;
        parse(buf, *class, &mut each);
        if !keep_going() {
            return Ok(());
        }
    }
}

fn parse(buf: &[u64], class: Class, each: &mut impl FnMut(Info<'_>)) {
    let (name_at, id_at, tag_at) = layout(class);
    let total = size_of_val(buf);
    // SAFETY: `u64` storage may be viewed as bytes and as `u16`; both views cover exactly `buf`.
    let (bytes, wide) = unsafe {
        (
            std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), total),
            std::slice::from_raw_parts(buf.as_ptr().cast::<u16>(), total / 2),
        )
    };
    let u32_at = |o: usize| bytes.get(o..o + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes);
    let u64_at = |o: usize| bytes.get(o..o + 8).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes);
    let mut at = 0;
    loop {
        let name_len = u32_at(at + 60) as usize / 2;
        let start = (at + name_at) / 2;
        let Some(name) = wide.get(start..start + name_len) else {
            return;
        };
        const DOT: u16 = b'.' as u16;
        if !matches!(name, [DOT] | [DOT, DOT] | []) {
            let attributes = u32_at(at + 56);
            each(Info {
                name,
                id: id_at.map_or(0, |o| u64_at(at + o)),
                attributes,
                reparse_tag: if attributes & ATTR_REPARSE != 0 { u32_at(at + tag_at) } else { 0 },
                size: u64_at(at + 40),
                modified: u64_at(at + 24) as i64,
            });
        }
        match u32_at(at) as usize {
            0 => return,
            next => at += next,
        }
    }
}

/// OneDrive and other cloud filter folders are real folders despite being reparse points.
pub fn is_cloud_tag(tag: u32) -> bool {
    tag & 0xFFFF_0FFF == 0x9000_001A
}

pub fn record_flags(attributes: u32, reparse_tag: u32) -> u8 {
    let mut f = 0;
    if attributes & ATTR_DIRECTORY != 0 {
        f |= flags::DIR;
    }
    if attributes & ATTR_HIDDEN != 0 {
        f |= flags::HIDDEN;
    }
    if attributes & ATTR_SYSTEM != 0 {
        f |= flags::SYSTEM;
    }
    if attributes & ATTR_REPARSE != 0 && !is_cloud_tag(reparse_tag) {
        f |= flags::REPARSE;
    }
    if attributes & ATTR_NOT_LOCAL != 0 {
        f |= flags::OFFLINE;
    }
    f
}

pub fn unix_time(filetime: i64) -> Option<i64> {
    (filetime > 0).then(|| (filetime - 116_444_736_000_000_000).div_euclid(10_000_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_drive_is_told_from_one_bad_folder() {
        for gone in [0xC000_00C4, 0xC000_0185, 0xC000_0203, 0xC000_020D, 0xC000_035C_u32] {
            assert!(is_device_gone(gone as i32), "{gone:#x}");
        }
        // Access denied, not found, a damaged folder, a bad block.
        for folder in [0xC000_0022, 0xC000_0034, 0xC000_0102, 0xC000_003F_u32] {
            assert!(!is_device_gone(folder as i32), "{folder:#x}");
        }
    }
}
