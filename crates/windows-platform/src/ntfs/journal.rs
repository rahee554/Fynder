//! Live changes from the NTFS change journal, without elevation.
//!
//! The volume is opened as `\\.\X:` with `FILE_TRAVERSE | SYNCHRONIZE` only, which is enough for
//! `FSCTL_QUERY_USN_JOURNAL` and `FSCTL_READ_UNPRIVILEGED_USN_JOURNAL`. Unprivileged reads return
//! records with **blank names** (also for the caller's own files), so the journal only says which
//! file ids changed; the current name, size and time are read by opening each id. A name is only
//! reported when the user may list its parent folder.
//!
//! Hard links: a changed file with several names is reported once, under the name in the folder of
//! the last journal record when there is one. Its other names come back with the next full scan.
//! For the same reason a new second name takes the place of the only name the index knew until then:
//! a change carries one name and the engine can not tell an added link from a rename.
//!
//! Waiting is a pending overlapped read (`BytesToWaitFor`), which works without elevation: nothing
//! wakes up until the journal grows, the timeout passes or the engine interrupts.
use super::{
    entry_flags, event, handle, overlapped, own, request, u16_at, u32_at, u64_at, unix_time, win,
    EXTEND_RECORD, RECORD_MASK, ROOT_RECORD,
};
use crate::fs::wake::Wake;
use index_engine::provider::{Change, Cursor, OwnedEntry, PollOutcome};
use search_core::{flags, CancelToken};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::OwnedHandle;
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Storage::FileSystem::{
    FileBasicInfo, FileIdInfo, FileIdType, FileNameInfo, FileStandardInfo, FindClose, FindFirstFileNameW,
    FindNextFileNameW, GetFileInformationByHandleEx, GetVolumeInformationW, OpenFileById, FILE_BASIC_INFO,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_ID_INFO,
    FILE_INFO_BY_HANDLE_CLASS, FILE_SHARE_MODE, FILE_STANDARD_INFO,
};
use windows::Win32::System::IO::DeviceIoControl;

const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00F4;
const FSCTL_READ_UNPRIVILEGED_USN_JOURNAL: u32 = 0x0009_03AB;

const FILE_LIST_DIRECTORY: u32 = 0x1;
const FILE_TRAVERSE: u32 = 0x20;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const SYNCHRONIZE: u32 = 0x10_0000;
const SHARE_ALL: u32 = 7;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
/// BACKUP_SEMANTICS | OPEN_REPARSE_POINT | OPEN_NO_RECALL: folders too, never follow or download.
const OPEN_FLAGS: u32 = 0x0200_0000 | 0x0020_0000 | 0x0010_0000;

const REASON_DELETE: u32 = 0x200;
const REASON_SECURITY: u32 = 0x800;
/// Data written/extended/truncated, create, delete, rename, security, basic info, hard link, reparse
/// point. Object id, named stream, compression, encryption and integrity changes are not asked for.
const REASONS: u32 =
    0x1 | 0x2 | 0x4 | 0x100 | 0x200 | 0x800 | 0x1000 | 0x2000 | 0x8000 | 0x1_0000 | 0x10_0000;

/// Distinct files resolved in one poll; the rest stays in the journal for the next one.
const BATCH: usize = 4096;
/// Lets the records of one operation arrive together, and bounds how often a busy volume wakes us.
const SETTLE: Duration = Duration::from_millis(250);

#[derive(Debug, PartialEq, Clone, Copy)]
struct UsnRecord {
    file: u64,
    parent: u64,
    usn: i64,
    reason: u32,
}

/// Parses the output of a journal read: the next USN followed by records. V2 and V3 records are
/// returned; other versions and ids that do not fit 64 bits are skipped. Stops at the first
/// malformed record. `None` when even the next USN is missing.
fn parse_usn(buf: &[u8], mut record: impl FnMut(UsnRecord)) -> Option<i64> {
    let next = u64_at(buf, 0)? as i64;
    let mut rest = &buf[8..];
    while let (Some(len), Some(major)) = (u32_at(rest, 0), u16_at(rest, 4)) {
        let len = len as usize;
        if len < 8 || len > rest.len() {
            break;
        }
        let (r, tail) = rest.split_at(len);
        rest = tail;
        let parsed = match major {
            2 if len >= 60 => Some(UsnRecord {
                file: u64_at(r, 8)?,
                parent: u64_at(r, 16)?,
                usn: u64_at(r, 24)? as i64,
                reason: u32_at(r, 40)?,
            }),
            3 if len >= 76 && u64_at(r, 16) == Some(0) && u64_at(r, 32) == Some(0) => Some(UsnRecord {
                file: u64_at(r, 8)?,
                parent: u64_at(r, 24)?,
                usn: u64_at(r, 40)? as i64,
                reason: u32_at(r, 56)?,
            }),
            _ => None,
        };
        if let Some(p) = parsed {
            record(p);
        }
    }
    Some(next)
}

#[derive(Debug, PartialEq, Clone, Copy)]
struct Touched {
    id: u64,
    /// Of the last record.
    parent: u64,
    deleted: bool,
    /// Any record was about access rights.
    security: bool,
}

/// Final state per file id, in order of first appearance.
#[derive(Default)]
struct Batch {
    files: Vec<Touched>,
    index: HashMap<u64, usize>,
}

impl Batch {
    /// False when the batch is full and `r` is about a new file.
    fn add(&mut self, r: UsnRecord) -> bool {
        let record = r.file & RECORD_MASK;
        if record < 16 || r.parent & RECORD_MASK == EXTEND_RECORD {
            return true; // metafiles, and the root, which is never a change
        }
        let deleted = r.reason & REASON_DELETE != 0;
        let security = r.reason & REASON_SECURITY != 0;
        let touched = Touched { id: r.file, parent: r.parent, deleted, security };
        match self.index.get(&r.file) {
            Some(&i) => {
                let security = security || self.files[i].security;
                self.files[i] = Touched { security, ..touched };
            }
            None if self.files.len() >= BATCH => return false,
            None => {
                self.index.insert(r.file, self.files.len());
                self.files.push(touched);
            }
        }
        true
    }
}

#[derive(Clone, Copy)]
struct JournalData {
    id: u64,
    first: i64,
    next: i64,
}

/// What a journal error means for the caller.
fn classify(e: io::Error) -> io::Result<PollOutcome> {
    match e.raw_os_error() {
        // delete in progress, not active, entry deleted, start not on a record
        Some(1178 | 1179 | 1181 | 87) => Ok(PollOutcome::Lost),
        // path/file not found, not ready, device gone, volume dismounted or changed, no media
        Some(2 | 3 | 21 | 55 | 433 | 1005 | 1006 | 1110 | 1112 | 1167) => Ok(PollOutcome::Offline),
        _ => Err(e),
    }
}

/// One volume's change journal. Never creates or modifies a journal.
pub struct Journal {
    /// `X:`
    drive: String,
    volume: Option<File>,
    event: OwnedHandle,
    wake: Wake,
}

/// Holds the records of one read while a batch is collected. Nothing this size stays allocated
/// while the journal is idle.
const READ: usize = 64 * 1024;
/// The pending read of an idle volume. It only signals that the journal grew; the records are then
/// read again.
const WAIT_READ: usize = 1024;

fn open_volume(drive: &str) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_TRAVERSE | SYNCHRONIZE)
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .open(format!(r"\\.\{drive}"))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

impl Journal {
    /// `root` starts with a drive letter (`C:`, `C:\`). Fails with `Unsupported` for file systems
    /// other than NTFS and with the Windows error when the volume has no active journal.
    pub fn open(root: &str) -> io::Result<Journal> {
        let b = root.as_bytes();
        if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "root must start with a drive letter"));
        }
        let drive = format!("{}:", b[0].to_ascii_uppercase() as char);
        let top = wide(&format!("{drive}\\"));
        let mut fs = [0u16; 16];
        // SAFETY: `top` is nul terminated and outlives the call.
        unsafe { GetVolumeInformationW(PCWSTR(top.as_ptr()), None, None, None, None, Some(&mut fs)) }
            .map_err(win)?;
        if String::from_utf16_lossy(&fs).trim_end_matches('\0') != "NTFS" {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "not NTFS"));
        }
        let journal =
            Journal { volume: Some(open_volume(&drive)?), drive, event: event()?, wake: Wake::new()? };
        journal.query()?;
        Ok(journal)
    }

    /// The current end of the journal: changes after this are reported by [`Journal::poll`].
    pub fn head(&self) -> io::Result<Cursor> {
        let j = self.query()?;
        Ok(Cursor { journal_id: j.id, next: j.next })
    }

    fn volume(&self) -> io::Result<&File> {
        self.volume.as_ref().ok_or_else(|| io::Error::from_raw_os_error(21))
    }

    fn query(&self) -> io::Result<JournalData> {
        let file = handle(self.volume()?);
        let mut out = [0u8; 80];
        let n = overlapped(file, &self.event, &mut || false, |ov| {
            // SAFETY: `out` outlives the request, which `overlapped` finishes before returning.
            unsafe {
                DeviceIoControl(
                    file,
                    FSCTL_QUERY_USN_JOURNAL,
                    None,
                    0,
                    Some(out.as_mut_ptr() as *mut c_void),
                    out.len() as u32,
                    None,
                    Some(ov),
                )
            }
        })?
        .unwrap_or(0) as usize;
        let out = &out[..n.min(out.len())];
        match (u64_at(out, 0), u64_at(out, 8), u64_at(out, 16)) {
            (Some(id), Some(first), Some(next)) => {
                Ok(JournalData { id, first: first as i64, next: next as i64 })
            }
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "short journal data")),
        }
    }

    /// Reads records from `start` into `buf`. With `wait_until` the request stays pending until
    /// the journal grows, that time passes or `cancel` fires.
    fn read(
        &self,
        buf: &mut [u8],
        journal_id: u64,
        start: i64,
        wait_until: Option<Instant>,
        cancel: &CancelToken,
    ) -> io::Result<usize> {
        let wait = wait_until.is_some();
        // READ_USN_JOURNAL_DATA_V1
        let mut input = [0u8; 48];
        input[0..8].copy_from_slice(&start.to_le_bytes());
        input[8..12].copy_from_slice(&REASONS.to_le_bytes());
        input[24..32].copy_from_slice(&u64::from(wait).to_le_bytes()); // BytesToWaitFor
        input[32..40].copy_from_slice(&journal_id.to_le_bytes());
        input[40..42].copy_from_slice(&2u16.to_le_bytes());
        input[42..44].copy_from_slice(&3u16.to_le_bytes());
        let file = handle(self.volume()?);
        let wake = &self.wake;
        let until_done = |done| match wait_until {
            Some(deadline) => wake.wait(Some(done), deadline, cancel),
            // Without `BytesToWaitFor` the request completes on its own.
            None => wake.wait(Some(done), Instant::now() + Duration::from_secs(60), cancel),
        };
        let n = request(file, &self.event, until_done, |ov| {
            // SAFETY: `input` and `buf` outlive the request, which `request` finishes.
            unsafe {
                DeviceIoControl(
                    file,
                    FSCTL_READ_UNPRIVILEGED_USN_JOURNAL,
                    Some(input.as_ptr() as *const c_void),
                    input.len() as u32,
                    Some(buf.as_mut_ptr() as *mut c_void),
                    buf.len() as u32,
                    None,
                    Some(ov),
                )
            }
        })?;
        Ok((n.unwrap_or(0) as usize).min(buf.len()))
    }

    /// Appends the changes after `cursor` to `out` and advances it, waiting up to `timeout` for the
    /// first one. See `index_engine::provider::Provider::poll`.
    pub fn poll(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome> {
        let deadline = Instant::now() + timeout;
        match self.run(cursor, out, deadline, cancel) {
            Ok(outcome) => Ok(outcome),
            Err(e) => {
                let outcome = classify(e)?;
                if outcome == PollOutcome::Offline {
                    self.volume = None; // reopened by the next poll
                }
                Ok(outcome)
            }
        }
    }

    fn run(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        deadline: Instant,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome> {
        if self.volume.is_none() {
            self.volume = Some(open_volume(&self.drive)?);
        }
        let had = out.len();
        let mut buf = Vec::new();
        while !cancel.is_cancelled() {
            let journal = self.query()?;
            if journal.id != cursor.journal_id || cursor.next < journal.first || cursor.next > journal.next {
                return Ok(PollOutcome::Lost);
            }
            let mut batch = Batch::default();
            let mut at = cursor.next;
            while at < journal.next && !cancel.is_cancelled() {
                buf.resize(READ, 0);
                let n = self.read(&mut buf, journal.id, at, None, cancel)?;
                let mut full_at = None;
                let next = parse_usn(&buf[..n], |r| {
                    if full_at.is_none() && !batch.add(r) {
                        full_at = Some(r.usn);
                    }
                });
                match (full_at, next) {
                    (Some(usn), _) => {
                        at = usn;
                        break;
                    }
                    (None, Some(next)) if next > at => at = next,
                    _ => break,
                }
            }
            if !self.resolve(&batch, out, cancel) {
                out.truncate(had);
                break;
            }
            // if the volume went away while resolving, keep the cursor so nothing is skipped
            if let Err(e) = self.query() {
                out.truncate(had);
                return Err(e);
            }
            cursor.next = at;
            if out.len() > had || Instant::now() >= deadline {
                break;
            }
            buf = Vec::new();
            self.read(&mut [0; WAIT_READ], journal.id, at, Some(deadline), cancel)?;
            self.wake.wait(None, Instant::now() + SETTLE, cancel)?;
        }
        Ok(PollOutcome::Ok)
    }

    /// False when cancelled part way.
    fn resolve(&self, batch: &Batch, out: &mut Vec<Change>, cancel: &CancelToken) -> bool {
        let mut listable = HashMap::new();
        let mut upserts = Vec::new();
        let mut deletes = Vec::new();
        let mut listings = Vec::new();
        // Scratch for FILE_NAME_INFO: the longest path there is.
        let mut name_buf = vec![0u64; if batch.files.is_empty() { 0 } else { 8200 }];
        for &Touched { id, parent, deleted, security } in &batch.files {
            if cancel.is_cancelled() {
                return false;
            }
            let state =
                if deleted { State::Gone } else { self.stat(id, parent, &mut listable, &mut name_buf) };
            match state {
                State::Present(e) => {
                    // `stat` has found the parent listable: below a closed folder nothing is asked.
                    if security && e.flags & flags::DIR != 0 {
                        listings.push(Change::Listing { id, listable: self.can_list(id, &mut listable) });
                    }
                    upserts.push(e);
                }
                State::Gone => deletes.push(Change::Delete(id)),
                State::Unknown => {}
            }
        }
        // Parents before children; deletes last so that entries moved out of a folder survive it.
        out.extend(parents_first(upserts).into_iter().map(Change::Upsert));
        out.append(&mut listings);
        out.append(&mut deletes);
        true
    }

    fn open_id(&self, id: u64, access: u32) -> io::Result<OwnedHandle> {
        let descriptor = FILE_ID_DESCRIPTOR {
            dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
            Type: FileIdType,
            Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id as i64 },
        };
        let volume = handle(self.volume()?);
        // SAFETY: the descriptor is initialised and `volume` is open.
        unsafe {
            OpenFileById(
                volume,
                &descriptor,
                access,
                FILE_SHARE_MODE(SHARE_ALL),
                None,
                FILE_FLAGS_AND_ATTRIBUTES(OPEN_FLAGS),
            )
        }
        .map(own)
        .map_err(win)
    }

    fn can_list(&self, dir: u64, cache: &mut HashMap<u64, bool>) -> bool {
        *cache
            .entry(dir)
            .or_insert_with(|| self.open_id(dir, FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES).is_ok())
    }

    fn stat(&self, id: u64, parent: u64, listable: &mut HashMap<u64, bool>, name_buf: &mut [u64]) -> State {
        let file = match self.open_id(id, FILE_READ_ATTRIBUTES) {
            Ok(f) => f,
            // gone (also reported as "invalid parameter"), or not ours to see
            Err(e) if matches!(e.raw_os_error(), Some(2 | 3 | 5 | 87 | 303)) => return State::Gone,
            Err(_) => return State::Unknown,
        };
        let (mut std_info, mut basic) = (FILE_STANDARD_INFO::default(), FILE_BASIC_INFO::default());
        if info(&file, FileStandardInfo, &mut std_info).is_err()
            || info(&file, FileBasicInfo, &mut basic).is_err()
        {
            return State::Unknown;
        }
        if std_info.DeletePending != 0 {
            return State::Gone;
        }
        if info(&file, FileNameInfo, &mut name_buf[..]).is_err() {
            return State::Unknown;
        }
        let path = volume_path(name_buf);
        if path.is_empty() || starts_with_extend(&path) {
            return State::Gone;
        }
        let dir = std_info.Directory != 0;
        let (path, parent) = if std_info.NumberOfLinks > 1 && !dir {
            match self.pick_link(&path, parent) {
                Some(found) => found,
                None => return State::Gone,
            }
        } else {
            (path, parent)
        };
        let Some(name) = path.rsplit(|&c| c == u16::from(b'\\')).next() else {
            return State::Unknown;
        };
        if name.is_empty() || id & RECORD_MASK == ROOT_RECORD || !self.can_list(parent, listable) {
            return State::Gone;
        }
        let flags = entry_flags(basic.FileAttributes, dir);
        State::Present(OwnedEntry {
            id,
            parent,
            name: name.to_vec(),
            size: (flags & flags::DIR == 0).then_some(std_info.EndOfFile.max(0) as u64),
            modified: Some(unix_time(basic.LastWriteTime.max(0) as u64)),
            flags,
        })
    }

    /// Among the names of a hard linked file, the one in folder `parent`, else the first in a folder
    /// the user can list. Returns the volume relative path and its folder id.
    fn pick_link(&self, path: &[u16], parent: u64) -> Option<(Vec<u16>, u64)> {
        let mut fallback = None;
        for link in link_names(&self.drive, path) {
            let slash = link.iter().rposition(|&c| c == u16::from(b'\\'))?;
            let mut dir = wide(&self.drive);
            dir.pop();
            dir.extend_from_slice(&link[..slash.max(1)]);
            let Ok(dir_id) = dir_id(&dir) else {
                continue;
            };
            if dir_id == parent {
                return Some((link, dir_id));
            }
            fallback.get_or_insert((link, dir_id));
        }
        fallback
    }
}

enum State {
    Present(OwnedEntry),
    Gone,
    /// Could not be read right now: leave the index as it is.
    Unknown,
}

/// Fills `out` from an open handle.
fn info<T: ?Sized>(
    file: &impl std::os::windows::io::AsRawHandle,
    class: FILE_INFO_BY_HANDLE_CLASS,
    out: &mut T,
) -> io::Result<()> {
    let size = std::mem::size_of_val(out) as u32;
    // SAFETY: `out` is writable plain data of `size` bytes, matching what `class` returns.
    unsafe {
        GetFileInformationByHandleEx(handle(file), class, out as *mut T as *mut u8 as *mut c_void, size)
    }
    .map_err(win)
}

/// The `FILE_NAME_INFO` in `buf`: a byte length, then the path from the volume root.
fn volume_path(buf: &[u64]) -> Vec<u16> {
    let units = buf.iter().flat_map(|w| (0..4).map(move |i| (w >> (16 * i)) as u16));
    let len = buf.first().map_or(0, |w| (*w as u32 / 2) as usize);
    units.skip(2).take(len).collect()
}

fn starts_with_extend(path: &[u16]) -> bool {
    path.iter().copied().take(9).eq(r"\$Extend\".encode_utf16())
}

/// Id of a folder the user can list.
pub(super) fn dir_id(path: &[u16]) -> io::Result<u64> {
    use std::os::windows::ffi::OsStringExt;
    let mut path = path.to_vec();
    if path.last() != Some(&u16::from(b'\\')) {
        path.push(u16::from(b'\\'));
    }
    let dir = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(SHARE_ALL)
        .custom_flags(OPEN_FLAGS)
        .open(std::ffi::OsString::from_wide(&path))?;
    let mut id = FILE_ID_INFO::default();
    info(&dir, FileIdInfo, &mut id)?;
    let mut low = [0; 8];
    low.copy_from_slice(&id.FileId.Identifier[..8]);
    Ok(u64::from_le_bytes(low))
}

/// All hard link names of the file at `path` (from the volume root), at most 64.
fn link_names(drive: &str, path: &[u16]) -> Vec<Vec<u16>> {
    // verbatim, so that long paths work
    let mut full: Vec<u16> = r"\\?\".encode_utf16().chain(drive.encode_utf16()).collect();
    full.extend_from_slice(path);
    full.push(0);
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: `full` is nul terminated; `buf` has `len` units.
    let find = unsafe { FindFirstFileNameW(PCWSTR(full.as_ptr()), 0, &mut len, PWSTR(buf.as_mut_ptr())) };
    let Ok(find) = find else {
        return Vec::new();
    };
    let mut names = Vec::new();
    loop {
        let n = (len as usize).min(buf.len());
        names.push(buf[..n].iter().copied().take_while(|&c| c != 0).collect());
        len = buf.len() as u32;
        // SAFETY: `find` is open and `buf` has `len` units.
        if names.len() >= 64 || unsafe { FindNextFileNameW(find, &mut len, PWSTR(buf.as_mut_ptr())) }.is_err()
        {
            break;
        }
    }
    // SAFETY: `find` came from FindFirstFileNameW and is closed once.
    let _ = unsafe { FindClose(find) };
    names
}

fn parents_first(entries: Vec<OwnedEntry>) -> Vec<OwnedEntry> {
    let index: HashMap<u64, usize> = entries.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
    let mut done = HashSet::new();
    let mut order = Vec::with_capacity(entries.len());
    let mut chain = Vec::new();
    for i in 0..entries.len() {
        let mut next = Some(i);
        while let Some(i) = next.filter(|&i| done.insert(i)) {
            chain.push(i);
            next = index.get(&entries[i].parent).copied();
        }
        order.extend(chain.drain(..).rev());
    }
    let mut slots: Vec<Option<OwnedEntry>> = entries.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots[i].take()).collect()
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{set_dacl, XorShift};
    use super::*;
    use index_engine::provider::Interrupter;
    use std::path::{Path, PathBuf};

    fn v2(file: u64, parent: u64, usn: i64, reason: u32) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[0..4].copy_from_slice(&64u32.to_le_bytes());
        r[4..6].copy_from_slice(&2u16.to_le_bytes());
        r[8..16].copy_from_slice(&file.to_le_bytes());
        r[16..24].copy_from_slice(&parent.to_le_bytes());
        r[24..32].copy_from_slice(&usn.to_le_bytes());
        r[40..44].copy_from_slice(&reason.to_le_bytes());
        r
    }

    fn v3(file: u64, parent: u64, usn: i64, reason: u32) -> Vec<u8> {
        let mut r = vec![0u8; 80];
        r[0..4].copy_from_slice(&80u32.to_le_bytes());
        r[4..6].copy_from_slice(&3u16.to_le_bytes());
        r[8..16].copy_from_slice(&file.to_le_bytes());
        r[24..32].copy_from_slice(&parent.to_le_bytes());
        r[40..48].copy_from_slice(&usn.to_le_bytes());
        r[56..60].copy_from_slice(&reason.to_le_bytes());
        r
    }

    fn buffer(next: i64, records: &[Vec<u8>]) -> Vec<u8> {
        let mut b = next.to_le_bytes().to_vec();
        records.iter().for_each(|r| b.extend_from_slice(r));
        b
    }

    fn parse(b: &[u8]) -> (Option<i64>, Vec<UsnRecord>) {
        let mut got = Vec::new();
        let next = parse_usn(b, |r| got.push(r));
        (next, got)
    }

    #[test]
    fn parses_v2_v3_and_skips_v4() {
        let mut v4 = v3(9, 9, 9, 9);
        v4[4] = 4;
        let mut refs = v3(7, 8, 1, 1);
        refs[16] = 1; // 128 bit id that does not fit
        let b = buffer(500, &[v2(100, 5, 10, 0x100), v4, refs, v3(101, 100, 20, 0x200)]);
        let (next, got) = parse(&b);
        assert_eq!(next, Some(500));
        let want = |file, parent, usn, reason| UsnRecord { file, parent, usn, reason };
        assert_eq!(got, [want(100, 5, 10, 0x100), want(101, 100, 20, 0x200)]);
        assert_eq!(parse(&[1, 2, 3]).0, None);
        let mut zero_length = buffer(1, &[v2(1, 1, 1, 1)]);
        zero_length[8..12].fill(0);
        assert!(parse(&zero_length).1.is_empty());
    }

    #[test]
    fn batch_keeps_only_the_final_state() {
        let mut batch = Batch::default();
        let r = |file, parent, reason| UsnRecord { file, parent, usn: 0, reason };
        for record in [
            r(100, 20, 0x1000),
            r(100, 30, 0x2000), // renamed: one entry, new parent
            r(101, 20, 0x100),
            r(101, 20, 0x8000_0300), // created and deleted: delete only
            r(8, 5, 0x1),            // metafile
            r(200, 11, 0x100),       // $Extend child
        ] {
            assert!(batch.add(record));
        }
        let touched = |id, parent, deleted, security| Touched { id, parent, deleted, security };
        assert_eq!(batch.files, [touched(100, 30, false, false), touched(101, 20, true, false)]);
        // A security change is not forgotten when the file is written afterwards.
        assert!(batch.add(r(100, 30, REASON_SECURITY)) && batch.add(r(100, 30, 0x1)));
        assert_eq!(batch.files[0], touched(100, 30, false, true));
        for i in 0..BATCH as u64 {
            batch.add(r(1000 + i, 20, 1));
        }
        assert!(!batch.add(r(99_999, 20, 1)));
        assert!(batch.add(r(100, 40, 1)));
    }

    #[test]
    fn upserts_put_parents_first() {
        let e = |id, parent| OwnedEntry { id, parent, name: vec![], size: None, modified: None, flags: 0 };
        let order: Vec<u64> = parents_first(vec![e(3, 2), e(9, 1), e(2, 1), e(1, 0), e(5, 6), e(6, 5)])
            .iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(order, [1, 2, 3, 9, 6, 5]);
    }

    #[test]
    fn mutated_buffers_never_panic() {
        let seed = buffer(500, &[v2(100, 5, 10, 0x100), v3(101, 100, 20, 0x200)]);
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        for _ in 0..200_000 {
            parse(&rng.mutate(&seed));
        }
    }

    #[test]
    fn errors_map_to_outcomes() {
        let of = |code| classify(io::Error::from_raw_os_error(code));
        assert_eq!(of(1181).unwrap(), PollOutcome::Lost);
        assert_eq!(of(1179).unwrap(), PollOutcome::Lost);
        assert_eq!(of(21).unwrap(), PollOutcome::Offline);
        assert!(of(5).is_err());
    }

    fn id_of(path: &Path) -> u64 {
        let f = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(SHARE_ALL)
            .custom_flags(OPEN_FLAGS)
            .open(path)
            .unwrap();
        let mut id = FILE_ID_INFO::default();
        info(&f, FileIdInfo, &mut id).unwrap();
        u64::from_le_bytes(id.FileId.Identifier[..8].try_into().unwrap())
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let p = std::env::temp_dir().join(format!("fynder-usn-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn journal() -> Option<Journal> {
        let temp = std::env::temp_dir();
        match Journal::open(temp.to_str()?) {
            Ok(j) => Some(j),
            Err(e) => {
                println!("SKIPPED: change journal not accessible: {e}");
                None
            }
        }
    }

    fn name(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// Polls until the journal is read up to where it is now.
    fn drain(j: &mut Journal, cursor: &mut Cursor, out: &mut Vec<Change>) {
        let end = j.head().unwrap().next;
        while cursor.next < end {
            let outcome = j.poll(cursor, out, Duration::ZERO, &CancelToken::never()).unwrap();
            assert_eq!(outcome, PollOutcome::Ok);
        }
    }

    fn about(out: &[Change], id: u64) -> Vec<&Change> {
        out.iter()
            .filter(|c| match c {
                Change::Upsert(e) => e.id == id,
                Change::Delete(d) => *d == id,
                _ => false,
            })
            .collect()
    }

    #[test]
    fn real_journal_reports_coalesced_changes() {
        let Some(mut j) = journal() else {
            return;
        };
        let tmp = TempDir::new("changes");
        let root = &tmp.0;
        let mut cursor = j.head().unwrap();
        let (a, b, gone_dir) = (root.join("a"), root.join("b"), root.join("gone-dir"));
        for d in [&a, &b, &gone_dir] {
            std::fs::create_dir(d).unwrap();
        }
        let first = a.join("first.txt");
        std::fs::write(&first, b"x").unwrap();
        let id = id_of(&first);
        let renamed = a.join("renamed.txt");
        std::fs::rename(&first, &renamed).unwrap();
        let moved = b.join("moved.txt");
        std::fs::rename(&renamed, &moved).unwrap();
        std::fs::write(&moved, b"hello journal").unwrap();
        let doomed = a.join("doomed.txt");
        std::fs::write(&doomed, b"bye").unwrap();
        let (doomed_id, gone_id) = (id_of(&doomed), id_of(&gone_dir));
        std::fs::remove_file(&doomed).unwrap();
        std::fs::remove_dir(&gone_dir).unwrap();
        let (a_id, b_id) = (id_of(&a), id_of(&b));

        let mut out = Vec::new();
        drain(&mut j, &mut cursor, &mut out);

        let [Change::Upsert(e)] = about(&out, id)[..] else {
            panic!("expected one upsert: {:?}", about(&out, id));
        };
        assert_eq!(e.name, name("moved.txt"));
        assert_eq!((e.parent, e.size, e.flags & flags::DIR), (b_id, Some(13), 0));
        assert!(e.modified.is_some_and(|m| m > 1_700_000_000));
        assert_eq!(about(&out, doomed_id), [&Change::Delete(doomed_id)]);
        assert_eq!(about(&out, gone_id), [&Change::Delete(gone_id)]);
        let at = |want| out.iter().position(|c| matches!(c, Change::Upsert(e) if e.id == want));
        assert!(at(a_id).unwrap() < at(b_id).unwrap());
        assert!(at(b_id).unwrap() < at(id).unwrap(), "parent after child");

        // A hard link is reported under the name in the folder that changed.
        let link = a.join("link.txt");
        std::fs::hard_link(&moved, &link).unwrap();
        out.clear();
        drain(&mut j, &mut cursor, &mut out);
        let [Change::Upsert(e)] = about(&out, id)[..] else {
            panic!("expected one upsert for the link: {:?}", about(&out, id));
        };
        assert_eq!((e.parent, &e.name), (a_id, &name("link.txt")));
    }

    #[test]
    fn real_journal_reports_lost_and_regained_access() {
        let Some(mut j) = journal() else {
            return;
        };
        let tmp = TempDir::new("access");
        let folder = tmp.0.join("hr");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("secret.txt"), b"x").unwrap();
        let id = id_of(&folder);
        let mut cursor = j.head().unwrap();
        let listing = |out: &[Change]| {
            out.iter().rev().find_map(|c| match c {
                Change::Listing { id: at, listable } if *at == id => Some(*listable),
                _ => None,
            })
        };
        // everyone: not FILE_LIST_DIRECTORY, but all else
        set_dacl(&folder, "D:P(D;;0x1;;;WD)(A;;FA;;;WD)");
        let mut closed = Vec::new();
        drain(&mut j, &mut cursor, &mut closed);
        set_dacl(&folder, "D:P(A;OICI;FA;;;WD)");
        let mut open = Vec::new();
        drain(&mut j, &mut cursor, &mut open);
        assert_eq!((listing(&closed), listing(&open)), (Some(false), Some(true)));
    }

    #[test]
    fn real_journal_latency_cancel_and_lost() {
        let Some(mut j) = journal() else {
            return;
        };
        let tmp = TempDir::new("latency");
        let mut cursor = j.head().unwrap();
        let never = CancelToken::never();
        let mut out = Vec::new();
        let mut samples = Vec::new();
        for round in 0..10 {
            drain(&mut j, &mut cursor, &mut out);
            out.clear();
            let file = tmp.0.join(format!("late-{round}.txt"));
            let want = name(&format!("late-{round}.txt"));
            let writer = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                let at = Instant::now();
                std::fs::write(file, b"1").unwrap();
                at
            });
            let start = Instant::now();
            while !out.iter().any(|c| matches!(c, Change::Upsert(e) if e.name == want)) {
                assert!(start.elapsed() < Duration::from_secs(10), "change not seen");
                j.poll(&mut cursor, &mut out, Duration::from_secs(5), &never).unwrap();
            }
            let seen = Instant::now();
            samples.push(seen.duration_since(writer.join().unwrap()));
        }
        samples.sort();
        // A read that did not complete on new records would take the whole 5 s.
        assert!(samples[samples.len() / 2] < Duration::from_secs(1), "{samples:?}");
        println!(
            "poll latency after create: median {:?}, max {:?}",
            samples[samples.len() / 2],
            samples[samples.len() - 1]
        );

        let source = search_core::cancel::CancelSource::default();
        let token = source.next();
        let interrupter = Interrupter::default();
        interrupter.install();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            source.next();
            interrupter.fire();
        });
        let start = Instant::now();
        // Other programs may produce changes first; keep waiting until the cancel arrives.
        while !token.is_cancelled() {
            j.poll(&mut cursor, &mut out, Duration::from_secs(30), &token).unwrap();
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        canceller.join().unwrap();

        let mut stale = Cursor { journal_id: cursor.journal_id ^ 1, ..cursor };
        let lost = j.poll(&mut stale, &mut out, Duration::ZERO, &never).unwrap();
        assert_eq!(lost, PollOutcome::Lost);
        let mut ahead = Cursor { next: i64::MAX, ..cursor };
        let lost = j.poll(&mut ahead, &mut out, Duration::ZERO, &never).unwrap();
        assert_eq!(lost, PollOutcome::Lost);
    }
}
