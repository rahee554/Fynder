//! NTFS volumes: elevated MFT scan, USN journal. Owner: SF-05.
pub mod elevated;
mod gate;
pub mod journal;
mod mft;

use search_core::flags;
use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::Win32::Foundation::{ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const RECORD_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
const ROOT_RECORD: u64 = 5;
const EXTEND_RECORD: u64 = 11;

/// Whether this process runs with an elevated token, which reading the MFT needs.
pub fn is_elevated() -> bool {
    let Ok(token) = process_token(TOKEN_QUERY) else {
        return false;
    };
    let mut elevation = TOKEN_ELEVATION::default();
    let size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
    let mut returned = 0;
    // SAFETY: the output points at a TOKEN_ELEVATION of the stated size.
    let ok = unsafe {
        GetTokenInformation(
            handle(&token),
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            size,
            &mut returned,
        )
    };
    ok.is_ok() && elevation.TokenIsElevated != 0
}

fn process_token(access: windows::Win32::Security::TOKEN_ACCESS_MASK) -> io::Result<OwnedHandle> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle is always valid and `token` receives a new handle.
    unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) }.map_err(win)?;
    Ok(own(token))
}

/// Takes ownership of a handle that a successful Win32 call just returned.
fn own(h: HANDLE) -> OwnedHandle {
    // SAFETY: callers pass only fresh, valid handles that nothing else closes.
    unsafe { OwnedHandle::from_raw_handle(h.0) }
}

fn handle(h: &impl AsRawHandle) -> HANDLE {
    HANDLE(h.as_raw_handle())
}

fn win(e: windows::core::Error) -> io::Error {
    let hr = e.code().0 as u32;
    if hr & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((hr & 0xFFFF) as i32)
    } else {
        io::Error::other(e.to_string())
    }
}

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: an unnamed manual reset event with default security.
    unsafe { CreateEventW(None, true, false, None) }.map(own).map_err(win)
}

/// Runs one overlapped request on `file` and returns the bytes transferred. `give_up` is checked
/// every 200 ms; once it is true the request is cancelled and `Ok(None)` returned. The request is
/// always finished before this returns, so the buffers `start` uses only have to outlive the call.
fn overlapped(
    file: HANDLE,
    event: &OwnedHandle,
    give_up: &mut dyn FnMut() -> bool,
    start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
) -> io::Result<Option<u32>> {
    let mut ov = OVERLAPPED { hEvent: handle(event), ..Default::default() };
    let mut cancelled = false;
    if let Err(e) = start(&mut ov) {
        if e.code() != ERROR_IO_PENDING.to_hresult() {
            return Err(win(e));
        }
        // SAFETY: `event` is a live event handle.
        while unsafe { WaitForSingleObject(handle(event), 200) } != WAIT_OBJECT_0 {
            if give_up() {
                // SAFETY: `ov` belongs to the request started above on `file`.
                let _ = unsafe { CancelIoEx(file, Some(&ov)) };
                cancelled = true;
                break;
            }
        }
    }
    let mut n = 0;
    // SAFETY: waits for the request that owns `ov`, so the kernel is done with it afterwards.
    match unsafe { GetOverlappedResult(file, &ov, &mut n, true) } {
        Ok(()) => Ok(Some(n)),
        Err(_) if cancelled => Ok(None),
        Err(e) => Err(win(e)),
    }
}

fn unix_time(filetime: u64) -> i64 {
    (filetime / 10_000_000) as i64 - 11_644_473_600
}

/// `search_core::flags` from Win32 file attribute bits.
fn entry_flags(attributes: u32, dir: bool) -> u8 {
    let mut f = 0;
    if dir {
        f |= flags::DIR;
    }
    if attributes & 0x2 != 0 {
        f |= flags::HIDDEN;
    }
    if attributes & 0x4 != 0 {
        f |= flags::SYSTEM;
    }
    if attributes & 0x400 != 0 {
        f |= flags::REPARSE;
    }
    // OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS
    if attributes & (0x1000 | 0x4_0000 | 0x40_0000) != 0 {
        f |= flags::OFFLINE;
    }
    f
}

// Little endian reads that return `None` past the end, for on-disk structures.
fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

#[cfg(test)]
mod testutil {
    /// Deterministic noise for the mutation tests.
    pub struct XorShift(pub u64);
    impl XorShift {
        pub fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        pub fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
        /// A copy of `seed` with a few bytes, words or the length changed.
        pub fn mutate(&mut self, seed: &[u8]) -> Vec<u8> {
            let mut b = seed.to_vec();
            for _ in 0..1 + self.below(8) {
                if b.is_empty() {
                    break;
                }
                let at = self.below(b.len());
                match self.below(4) {
                    0 => b[at] = self.next() as u8,
                    1 => b[at] = 0xFF,
                    2 => {
                        let v = [0u32, 1, 7, 8, 0x7FFF_FFFF, u32::MAX][self.below(6)];
                        for (d, s) in b[at..].iter_mut().zip(v.to_le_bytes()) {
                            *d = s;
                        }
                    }
                    _ => b.truncate(at),
                }
            }
            b
        }
    }
}
