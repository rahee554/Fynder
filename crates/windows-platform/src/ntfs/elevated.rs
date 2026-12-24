//! The "turbo scan": a short lived elevated copy of our own exe reads the MFTs and streams the
//! entries back over private named pipes. One [`Session`] is one helper and one UAC prompt for any
//! number of volumes; nothing elevated stays resident.
//!
//! Each volume has its own pipe (`<random base>-<letter>`, all created before the helper starts) and
//! its own helper thread, so volumes never wait for each other. Closing a pipe end is the only
//! signal: the helper stops that volume when the app drops its end (cancel, dropped session, app
//! gone), and the app sees a truncated stream when the helper dies.
//!
//! Stream: magic and version; per entry a `u16` body length and the body (id, parent, flags,
//! presence bits, size, modified, security id of a folder, UTF-16 name); a zero length; then the
//! trailer (cursor, complete, skipped, entry count).
//!
//! The stream names everything on the volume. What this user may not list is dropped on our side,
//! before it reaches the index (see `gate`), but it does pass through this process' memory.
use super::gate::{self, Gate, Listing};
use super::mft::{self, RecordSink};
use super::{event, handle, overlapped, own, process_token, win};
use index_engine::provider::{Cursor, EntrySink, FileId, RawEntry, ScanOutcome};
use search_core::cancel::CancelSource;
use search_core::CancelToken;
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::OwnedHandle;
use std::path::{Component, Path, Prefix};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    LocalFree, ERROR_CANCELLED, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, ReadFile, FILE_FLAGS_AND_ATTRIBUTES};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    NAMED_PIPE_MODE,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessId, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};

const PIPE_PREFIX: &str = r"\\.\pipe\fynder-mft-";
const HEADER: &[u8; 8] = b"SFMFT\0\x02\0";
/// id, parent, flags, presence, size, modified, security id
const FIXED: usize = 8 + 8 + 1 + 1 + 8 + 8 + 4;
const MAX_NAME: usize = 255;
const MAX_ENTRIES: u64 = 100_000_000;

/// The helper gives up when nothing has been read from it for this long (up to twice this).
const IDLE: Duration = Duration::from_secs(300);

/// Command line switch the app must dispatch to [`helper_main`]: `--mft-helper <letters> <pipe>`.
pub const HELPER_ARG: &str = "--mft-helper";

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("helper stream: {what}"))
}

struct Encoder<'a, W: Write> {
    out: W,
    count: u64,
    error: Option<io::Error>,
    /// Stops the scan once the reader is gone.
    stop: &'a CancelSource,
}

impl<'a, W: Write> Encoder<'a, W> {
    fn new(mut out: W, stop: &'a CancelSource) -> io::Result<Self> {
        out.write_all(HEADER)?;
        Ok(Encoder { out, count: 0, error: None, stop })
    }

    fn entry(&mut self, e: RawEntry<'_>, security: u32) -> io::Result<()> {
        let mut b = [0u8; 2 + FIXED + MAX_NAME * 2];
        let len = FIXED + e.name.len() * 2;
        b[0..2].copy_from_slice(&(len as u16).to_le_bytes());
        b[2..10].copy_from_slice(&e.id.to_le_bytes());
        b[10..18].copy_from_slice(&e.parent.to_le_bytes());
        b[18] = e.flags;
        b[19] = u8::from(e.size.is_some()) | u8::from(e.modified.is_some()) << 1;
        b[20..28].copy_from_slice(&e.size.unwrap_or(0).to_le_bytes());
        b[28..36].copy_from_slice(&e.modified.unwrap_or(0).to_le_bytes());
        b[36..40].copy_from_slice(&security.to_le_bytes());
        for (d, u) in b[40..].as_chunks_mut::<2>().0.iter_mut().zip(e.name) {
            *d = u.to_le_bytes();
        }
        self.out.write_all(&b[..2 + len])
    }

    fn finish(mut self, outcome: ScanOutcome) -> io::Result<()> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        let cursor = outcome.cursor.unwrap_or_default();
        self.out.write_all(&0u16.to_le_bytes())?;
        self.out.write_all(&[u8::from(outcome.cursor.is_some())])?;
        self.out.write_all(&cursor.journal_id.to_le_bytes())?;
        self.out.write_all(&cursor.next.to_le_bytes())?;
        self.out.write_all(&[u8::from(outcome.complete)])?;
        self.out.write_all(&outcome.skipped.to_le_bytes())?;
        self.out.write_all(&self.count.to_le_bytes())?;
        self.out.flush()
    }
}

impl<W: Write> RecordSink for Encoder<'_, W> {
    fn push(&mut self, e: RawEntry<'_>, security: u32) {
        if self.error.is_some() || e.name.is_empty() || e.name.len() > MAX_NAME {
            return;
        }
        match self.entry(e, security) {
            Ok(()) => self.count += 1,
            Err(e) => {
                self.error = Some(e);
                self.stop.next();
            }
        }
    }
}

fn take<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    input.read_exact(&mut b)?;
    Ok(b)
}

fn boolean(input: &mut impl Read) -> io::Result<bool> {
    match take::<1>(input)? {
        [0] => Ok(false),
        [1] => Ok(true),
        _ => Err(invalid("flag")),
    }
}

/// Decodes a helper stream, which is untrusted input. Any malformed, truncated or trailing byte is
/// an error, so the caller keeps its previous index. Entries whose name can not be valid are skipped:
/// a damaged or oddly made volume has some.
fn decode(
    mut input: impl Read,
    sink: &mut dyn RecordSink,
    progress: &dyn Fn(u64),
    cancel: &CancelToken,
) -> io::Result<ScanOutcome> {
    if &take::<8>(&mut input)? != HEADER {
        return Err(invalid("header"));
    }
    let mut body = [0u8; FIXED + MAX_NAME * 2];
    let mut name = [0u16; MAX_NAME];
    let mut count = 0u64;
    loop {
        let len = u16::from_le_bytes(take(&mut input)?) as usize;
        if len == 0 {
            break;
        }
        if len <= FIXED || len > body.len() || !(len - FIXED).is_multiple_of(2) || count >= MAX_ENTRIES {
            return Err(invalid("entry length"));
        }
        input.read_exact(&mut body[..len])?;
        let mut b = &body[..len];
        let id = u64::from_le_bytes(take(&mut b)?);
        let parent = u64::from_le_bytes(take(&mut b)?);
        let [flags, has] = take(&mut b)?;
        let size = u64::from_le_bytes(take(&mut b)?);
        let modified = i64::from_le_bytes(take(&mut b)?);
        let security = u32::from_le_bytes(take(&mut b)?);
        if flags & !0x1F != 0 || has > 3 {
            return Err(invalid("entry flags"));
        }
        let units = &mut name[..(len - FIXED) / 2];
        for (u, c) in units.iter_mut().zip(b.as_chunks::<2>().0) {
            *u = u16::from_le_bytes(*c);
        }
        if !units.iter().any(|&u| u == 0 || u == u16::from(b'\\') || u == u16::from(b'/')) {
            let size = (has & 1 != 0).then_some(size);
            let modified = (has & 2 != 0).then_some(modified);
            sink.push(RawEntry { id, parent, name: units, size, modified, flags }, security);
        }
        count += 1;
        if count.is_multiple_of(50_000) {
            progress(count);
            if cancel.is_cancelled() {
                return Err(io::Error::other("cancelled"));
            }
        }
    }
    let has_cursor = boolean(&mut input)?;
    let journal_id = u64::from_le_bytes(take(&mut input)?);
    let next = i64::from_le_bytes(take(&mut input)?);
    let complete = boolean(&mut input)?;
    let skipped = u64::from_le_bytes(take(&mut input)?);
    if u64::from_le_bytes(take(&mut input)?) != count {
        return Err(invalid("entry count"));
    }
    if input.read(&mut [0])? != 0 {
        return Err(invalid("trailing bytes"));
    }
    progress(count);
    Ok(ScanOutcome { cursor: has_cursor.then_some(Cursor { journal_id, next }), complete, skipped })
}

fn valid_pipe_name(name: &str) -> bool {
    name.strip_prefix(PIPE_PREFIX)
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')))
}

#[link(name = "bcryptprimitives", kind = "raw-dylib")]
extern "system" {
    fn ProcessPrng(data: *mut u8, len: usize) -> i32;
}

fn random_pipe_name() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    // SAFETY: writes exactly `bytes.len()` bytes into `bytes`.
    if unsafe { ProcessPrng(bytes.as_mut_ptr(), bytes.len()) } == 0 {
        return Err(io::Error::other("no random numbers"));
    }
    Ok(format!("{PIPE_PREFIX}{:032x}", u128::from_le_bytes(bytes)))
}

fn image_of(pid: u32) -> io::Result<String> {
    // SAFETY: asks only for limited information; failure is returned as an error.
    let process = own(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map_err(win)?);
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` has `len` units.
    unsafe {
        QueryFullProcessImageNameW(
            handle(&process),
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .map_err(win)?;
    Ok(String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]).to_lowercase())
}

fn volume_pipe(base: &str, letter: char) -> String {
    format!("{base}-{letter}")
}

/// `CDE`: capital drive letters, each once.
fn valid_letters(letters: &str) -> bool {
    !letters.is_empty()
        && letters.bytes().all(|c| c.is_ascii_uppercase())
        && letters.bytes().enumerate().all(|(i, c)| !letters.as_bytes()[..i].contains(&c))
}

/// Entry point of the elevated copy of the app; `args` is everything after [`HELPER_ARG`]. Call it
/// before anything else and exit with the result: 0 done, 2 bad arguments, 3 no pipe, 4 the pipe is
/// not served by this program, 5 a scan failed or was not read to the end, 6 idle for too long, 7 the
/// program folder could not be taken out of the DLL search.
pub fn helper_main(args: &[String]) -> i32 {
    // First of all: this process is elevated, and other programs of the user may be able to put a DLL
    // next to our exe. DLLs that were loaded before `main` are up to the linker (DEPENDENTLOADFLAG).
    // SAFETY: only changes where later loads look.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }.is_err() {
        return 7;
    }
    let [letters, base] = args else { return 2 };
    if !valid_letters(letters) || !valid_pipe_name(base) {
        return 2;
    }
    serve(letters, base, IDLE, |letter, sink, cancel| {
        mft::scan_mft(&format!("{letter}:"), sink, &|_| {}, cancel)
    })
}

/// Counts the writes that got through, to tell a slow reader from an absent one.
struct Counted {
    pipe: File,
    writes: Arc<AtomicU64>,
}

impl Write for Counted {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.pipe.write(b)?;
        self.writes.fetch_add(1, Ordering::Relaxed);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Connects to one volume's pipe and streams the scan into it. Returns the exit code.
fn serve_volume<F>(letter: char, name: &str, writes: Arc<AtomicU64>, scan: &F) -> i32
where
    F: Fn(char, &mut dyn RecordSink, &CancelToken) -> io::Result<ScanOutcome>,
{
    // SECURITY_IDENTIFICATION: whoever serves the pipe can not impersonate this elevated process.
    let Ok(pipe) = OpenOptions::new().write(true).security_qos_flags(0x0001_0000).open(name) else {
        return 3;
    };
    let mut server = 0;
    // SAFETY: `pipe` is an open pipe handle and `server` a writable u32.
    if unsafe { GetNamedPipeServerProcessId(handle(&pipe), &mut server) }.is_err() {
        return 4;
    }
    // SAFETY: no preconditions.
    let me = unsafe { GetCurrentProcessId() };
    match (image_of(server), image_of(me)) {
        (Ok(a), Ok(b)) if a == b => {}
        _ => return 4,
    }
    let Ok(drain) = pipe.try_clone() else { return 3 };
    let stop = CancelSource::default();
    let token = stop.next();
    let out = BufWriter::with_capacity(1 << 20, Counted { pipe, writes });
    let result = Encoder::new(out, &stop).and_then(|mut enc| {
        let outcome = scan(letter, &mut enc, &token)?;
        enc.finish(outcome)
    });
    // Stay connected until the app has read everything (FlushFileBuffers), so that this process does
    // not end before the app looks at the pipe. Fails at once if the app has closed its end.
    let _ = drain.sync_all();
    i32::from(result.is_err()) * 5
}

/// The helper: one thread per volume. Returns when all are done, or when no thread has got a write
/// through for `idle`; the caller then exits the process, which ends the threads still blocked.
fn serve<F>(letters: &str, base: &str, idle: Duration, scan: F) -> i32
where
    F: Fn(char, &mut dyn RecordSink, &CancelToken) -> io::Result<ScanOutcome> + Send + Sync + 'static,
{
    let scan = Arc::new(scan);
    let writes = Arc::new(AtomicU64::new(0));
    let (done, finished) = channel();
    for letter in letters.chars() {
        let (scan, writes, done) = (scan.clone(), writes.clone(), done.clone());
        let name = volume_pipe(base, letter);
        std::thread::spawn(move || {
            let _ = done.send(serve_volume(letter, &name, writes, &*scan));
        });
    }
    drop(done);
    let (mut left, mut worst, mut seen) = (letters.len(), 0, 0);
    while left > 0 {
        match finished.recv_timeout(idle) {
            Ok(code) => {
                worst = worst.max(code);
                left -= 1;
            }
            Err(RecvTimeoutError::Timeout) => {
                let now = writes.load(Ordering::Relaxed);
                if now == seen {
                    return 6;
                }
                seen = now;
            }
            // a thread panicked
            Err(RecvTimeoutError::Disconnected) => return 5,
        }
    }
    worst
}

/// The pipe server: one instance, local only, for this user and Administrators.
fn create_pipe(name: &[u16]) -> io::Result<OwnedHandle> {
    let token = process_token(TOKEN_QUERY)?;
    let mut buf = [0u64; 32]; // TOKEN_USER and its SID, aligned
    let mut len = 0;
    // SAFETY: `buf` is writable and as large as stated.
    unsafe {
        GetTokenInformation(
            handle(&token),
            TokenUser,
            Some(buf.as_mut_ptr() as *mut c_void),
            std::mem::size_of_val(&buf) as u32,
            &mut len,
        )
    }
    .map_err(win)?;
    let mut sid = PWSTR::null();
    // SAFETY: on success `buf` holds a TOKEN_USER whose SID points into `buf`.
    let user = unsafe {
        ConvertSidToStringSidW((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid, &mut sid).map_err(win)?;
        let user = sid.to_string();
        LocalFree(Some(HLOCAL(sid.0 as *mut c_void)));
        user.map_err(|_| io::Error::other("bad SID"))?
    };
    let sddl: Vec<u16> = format!("D:P(A;;GA;;;{user})(A;;GA;;;BA)").encode_utf16().chain([0]).collect();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl` is nul terminated; the descriptor is freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), 1, &mut descriptor, None)
    }
    .map_err(win)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    // PIPE_ACCESS_INBOUND | FIRST_PIPE_INSTANCE | OVERLAPPED; byte mode | REJECT_REMOTE_CLIENTS
    // SAFETY: `name` is nul terminated and `attributes` lives across the call.
    let pipe = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0x1 | 0x0008_0000 | 0x4000_0000),
            NAMED_PIPE_MODE(0x8),
            1,
            0,
            1 << 20,
            0,
            Some(&attributes),
        )
    };
    let error = io::Error::last_os_error();
    // SAFETY: allocated by the conversion above, not used after this.
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    if pipe.is_invalid() {
        return Err(error);
    }
    Ok(own(pipe))
}

fn exited(process: &OwnedHandle) -> bool {
    // SAFETY: `process` is an open process handle.
    unsafe { WaitForSingleObject(handle(process), 0) == WAIT_OBJECT_0 }
}

/// Whether `file`, with links resolved, is on a fixed drive of this computer.
fn on_fixed_drive(file: &Path) -> bool {
    let Ok(real) = file.canonicalize() else { return false };
    let Some(Component::Prefix(prefix)) = real.components().next() else { return false };
    let (Prefix::VerbatimDisk(letter) | Prefix::Disk(letter)) = prefix.kind() else { return false };
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: `root` is nul terminated and outlives the call.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
}

/// Whether any one of `rights` is granted, or can not be ruled out. Creates and changes nothing.
fn grants_any(path: &Path, rights: &[u32]) -> bool {
    const ACCESS_DENIED: i32 = 5;
    rights.iter().any(|&right| {
        let opened = OpenOptions::new()
            .access_mode(right)
            .share_mode(7)
            .custom_flags(0x0200_0000) // BACKUP_SEMANTICS, to open folders
            .open(path);
        !matches!(opened, Err(e) if e.raw_os_error() == Some(ACCESS_DENIED))
    })
}

fn is_protected(exe: &Path) -> bool {
    protected_by(exe, grants_any)
}

fn protected_by(exe: &Path, grants: impl Fn(&Path, &[u32]) -> bool) -> bool {
    const DELETE: u32 = 0x1_0000;
    const WRITE_DAC: u32 = 0x4_0000;
    const WRITE_OWNER: u32 = 0x8_0000;
    // write and append data; for a folder these mean adding files and subfolders
    const WRITE: u32 = 0x2;
    const APPEND: u32 = 0x4;
    const DELETE_CHILD: u32 = 0x40;
    let Some(folder) = exe.parent() else { return false };
    // A folder further up that can be renamed, or lets its children be, allows a swap of the whole
    // path. A drive root can not be renamed.
    let swappable = |up: &Path| {
        let own = if up.parent().is_some() { DELETE } else { DELETE_CHILD };
        grants(up, &[DELETE_CHILD, WRITE_DAC, WRITE_OWNER, own])
    };
    !grants(exe, &[WRITE, APPEND, DELETE, WRITE_DAC, WRITE_OWNER])
        && !grants(folder, &[WRITE, APPEND, DELETE_CHILD, DELETE, WRITE_DAC, WRITE_OWNER])
        && !folder.ancestors().skip(1).any(swappable)
}

/// Whether neither our exe, its folder nor a folder above can be changed by this unelevated user, and so not by other
/// programs of the user either. If false, what a turbo scan elevates could have been swapped: the
/// settings page then recommends the installation for all users. False in an elevated process.
pub fn exe_is_protected() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_protected(&exe))
}

/// Starts this exe elevated; shows the UAC prompt and blocks until it is answered. Refuses, without a
/// prompt, to elevate a program from a network or removable drive.
fn launch(parameters: &str) -> io::Result<OwnedHandle> {
    use std::os::windows::ffi::OsStrExt;
    let exe = std::env::current_exe()?;
    if !on_fixed_drive(&exe) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Fynder must be on a fixed drive of this computer for this",
        ));
    }
    let exe: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let parameters: Vec<u16> = parameters.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: 0,
        ..Default::default()
    };
    // SAFETY: the strings outlive the call; COM is uninitialised only if this call initialised it.
    let result = unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = ShellExecuteExW(&mut info);
        if com.is_ok() {
            CoUninitialize();
        }
        result
    };
    match result {
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "elevation was refused"))
        }
        Err(e) => Err(win(e)),
        Ok(()) if info.hProcess == HANDLE::default() => Err(io::Error::other("helper not started")),
        Ok(()) => Ok(own(info.hProcess)),
    }
}

struct PipeReader<'a> {
    pipe: &'a OwnedHandle,
    event: OwnedHandle,
    cancel: &'a CancelToken,
}

impl Read for PipeReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let pipe = handle(self.pipe);
        let cancel = self.cancel;
        let read = overlapped(pipe, &self.event, &mut || cancel.is_cancelled(), |ov| {
            // SAFETY: `buf` outlives the request, which `overlapped` finishes before returning.
            unsafe { ReadFile(pipe, Some(buf), None, Some(ov)) }
        });
        match read {
            Ok(Some(n)) => Ok(n as usize),
            Ok(None) => Err(io::Error::other("cancelled")),
            Err(e) if e.raw_os_error() == Some(109) => Ok(0), // the writer closed the pipe
            Err(e) => Err(e),
        }
    }
}

/// One elevated helper for the volumes named at [`Session::start`]. Dropping it ends the helper.
pub struct Session {
    helper: OwnedHandle,
    /// Taken by the one [`Session::scan`] of each volume; dropping the pipe stops the helper's scan.
    pipes: Vec<(char, Mutex<Option<OwnedHandle>>)>,
}

impl Session {
    /// Starts the helper. **Call only from an explicit user action** (a button press): it shows one
    /// UAC prompt and blocks until it is answered. Refusal is `ErrorKind::PermissionDenied`; no,
    /// repeated or non-letter `volumes` are `ErrorKind::InvalidInput`, and an exe that is not on a fixed
    /// local drive is `ErrorKind::Unsupported`, both without a prompt.
    pub fn start(volumes: &[char]) -> io::Result<Session> {
        Session::with_helper(volumes, |letters, base| launch(&format!("{HELPER_ARG} {letters} {base}")))
    }

    /// `launch` gets the helper's arguments and returns its process handle.
    fn with_helper(
        volumes: &[char],
        launch: impl FnOnce(&str, &str) -> io::Result<OwnedHandle>,
    ) -> io::Result<Session> {
        let letters: String = volumes.iter().map(char::to_ascii_uppercase).collect();
        if !valid_letters(&letters) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let base = random_pipe_name()?;
        let pipes = letters
            .chars()
            .map(|letter| {
                let name: Vec<u16> = volume_pipe(&base, letter).encode_utf16().chain([0]).collect();
                Ok((letter, Mutex::new(Some(create_pipe(&name)?))))
            })
            .collect::<io::Result<_>>()?;
        Ok(Session { helper: launch(&letters, &base)?, pipes })
    }

    /// Reads one volume's scan; threads for different volumes may call this at the same time. Each
    /// volume can be read once (`InvalidInput` otherwise, or if it was not named at the start).
    /// Cancelling gives `complete: false`. A dead helper or a damaged stream is an error.
    ///
    /// Folders that this process can not list are marked `flags::UNLISTED` and counted in `skipped`;
    /// their content is still pushed, and it is the engine's builder that drops it. Any other sink has
    /// to do the same. It is an error if the root of the volume can not be listed.
    pub fn scan(
        &self,
        volume: char,
        sink: &mut dyn EntrySink,
        progress: &dyn Fn(u64),
        cancel: &CancelToken,
    ) -> io::Result<ScanOutcome> {
        super::refuse_raised()?;
        let root = gate::open_root(volume);
        let check = root.map(|root| move |id| gate::listing(&root, id));
        self.scan_checked(volume, sink, progress, cancel, check)
    }

    fn scan_checked(
        &self,
        volume: char,
        sink: &mut dyn EntrySink,
        progress: &dyn Fn(u64),
        cancel: &CancelToken,
        check: io::Result<impl Fn(FileId) -> Listing + Sync>,
    ) -> io::Result<ScanOutcome> {
        let volume = volume.to_ascii_uppercase();
        let pipe = self
            .pipes
            .iter()
            .find(|(letter, _)| *letter == volume)
            .and_then(|(_, pipe)| pipe.lock().unwrap_or_else(PoisonError::into_inner).take())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "volume not in this session or already read")
            })?;
        let cancelled = ScanOutcome { cursor: None, complete: false, skipped: 0 };
        if cancel.is_cancelled() {
            return Ok(cancelled);
        }
        let check = check?;
        let mut gate = Gate::new(sink);
        let outcome = match receive(&pipe, &self.helper, &mut gate, progress, cancel) {
            Err(_) if cancel.is_cancelled() => return Ok(cancelled),
            other => other?,
        };
        if !outcome.complete {
            return Ok(outcome);
        }
        Ok(match gate.finish(&check, cancel) {
            Some(closed) => ScanOutcome { skipped: outcome.skipped.saturating_add(closed), ..outcome },
            None => cancelled,
        })
    }
}

fn receive(
    pipe: &OwnedHandle,
    helper: &OwnedHandle,
    sink: &mut dyn RecordSink,
    progress: &dyn Fn(u64),
    cancel: &CancelToken,
) -> io::Result<ScanOutcome> {
    let file = handle(pipe);
    let event = event()?;
    let mut give_up = || cancel.is_cancelled() || exited(helper);
    let connected = overlapped(file, &event, &mut give_up, |ov| {
        // SAFETY: `ov` is finished by `overlapped` before it returns.
        match unsafe { ConnectNamedPipe(file, Some(ov)) } {
            // already connected: nothing is pending and the event will not be set
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => {
                // SAFETY: signals our own event so that the wait below completes.
                unsafe { windows::Win32::System::Threading::SetEvent((*ov).hEvent) }
            }
            other => other,
        }
    })?;
    if connected.is_none() {
        return Err(io::Error::other("the helper ended without connecting"));
    }
    let mut client = 0;
    // SAFETY: `file` is the connected pipe; `helper` is an open process handle.
    let expected = unsafe {
        GetNamedPipeClientProcessId(file, &mut client).map_err(win)?;
        GetProcessId(handle(helper))
    };
    if expected == 0 || client != expected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "another process connected to the helper pipe",
        ));
    }
    let reader = PipeReader { pipe, event, cancel };
    decode(BufReader::with_capacity(1 << 20, reader), sink, progress, cancel)
}

#[cfg(test)]
mod tests {
    use super::super::testutil::XorShift;
    use super::*;
    use index_engine::provider::OwnedEntry;
    use search_core::flags;
    use std::thread::JoinHandle;
    use windows::Win32::System::Threading::{SetEvent, PROCESS_SYNCHRONIZE};

    #[derive(Default)]
    struct Collect(Vec<OwnedEntry>, Vec<u32>);
    impl RecordSink for Collect {
        fn push(&mut self, e: RawEntry<'_>, security: u32) {
            self.1.push(security);
            EntrySink::push(self, e);
        }
    }
    impl EntrySink for Collect {
        fn push(&mut self, e: RawEntry<'_>) {
            self.0.push(OwnedEntry {
                id: e.id,
                parent: e.parent,
                name: e.name.to_vec(),
                size: e.size,
                modified: e.modified,
                flags: e.flags,
            });
        }
    }

    fn entries() -> Vec<OwnedEntry> {
        let entry =
            |id, n: Vec<u16>, size, modified| OwnedEntry { id, parent: 5, name: n, size, modified, flags: 3 };
        vec![
            entry(1, vec![0xD800], None, Some(-1)),
            entry(2, vec![b'x'.into(); MAX_NAME], Some(u64::MAX), None),
        ]
    }

    fn security_of(id: u64) -> u32 {
        0xA0B0_0000 + id as u32
    }

    const OUTCOME: ScanOutcome =
        ScanOutcome { cursor: Some(Cursor { journal_id: 9, next: 10 }), complete: true, skipped: 2 };

    fn stream(outcome: ScanOutcome) -> Vec<u8> {
        let stop = CancelSource::default();
        let mut out = Vec::new();
        let mut enc = Encoder::new(&mut out, &stop).unwrap();
        for e in entries() {
            let OwnedEntry { id, parent, ref name, size, modified, flags } = e;
            enc.push(RawEntry { id, parent, name, size, modified, flags }, security_of(id));
        }
        enc.finish(outcome).unwrap();
        out
    }

    fn read(b: &[u8]) -> io::Result<(ScanOutcome, Vec<OwnedEntry>)> {
        let mut got = Collect::default();
        let outcome = decode(b, &mut got, &|_| {}, &CancelToken::never())?;
        assert!(got.0.iter().zip(&got.1).all(|(e, s)| *s == security_of(e.id)));
        Ok((outcome, got.0))
    }

    #[test]
    fn round_trip() {
        assert_eq!(read(&stream(OUTCOME)).unwrap(), (OUTCOME, entries()));
        let no_journal = ScanOutcome { cursor: None, complete: false, skipped: 0 };
        assert_eq!(read(&stream(no_journal)).unwrap().0, no_journal);
    }

    #[test]
    fn truncated_and_corrupted_streams_are_errors() {
        let good = stream(OUTCOME);
        for n in 0..good.len() {
            assert!(read(&good[..n]).is_err(), "accepted {n} bytes");
        }
        let mut extra = good.clone();
        extra.push(0);
        assert!(read(&extra).is_err());
        let corrupt = |at: usize, value: u8| {
            let mut b = good.clone();
            b[at] = value;
            read(&b).is_err()
        };
        assert!(corrupt(0, b'X'), "magic");
        assert!(corrupt(6, 1), "version");
        assert!(corrupt(8, 1), "entry length");
        assert!(corrupt(9, 0xFF), "huge entry");
        assert!(corrupt(8 + 2 + 16, 0x80), "flags");
        assert!(corrupt(8 + 2 + 16, 3 | flags::UNLISTED), "the mark is ours to set");
        assert!(corrupt(good.len() - 8, 3), "count");
    }

    #[test]
    fn entries_with_impossible_names_are_skipped() {
        for unit in [0, b'\\', b'/'] {
            let mut b = stream(OUTCOME);
            b[8 + 2 + FIXED..][..2].copy_from_slice(&[unit, 0]);
            assert_eq!(read(&b).unwrap(), (OUTCOME, entries()[1..].to_vec()));
        }
    }

    #[test]
    fn mutated_streams_never_panic() {
        let good = stream(OUTCOME);
        let mut rng = XorShift(0xD1B5_4A32_D192_ED03);
        for _ in 0..200_000 {
            let _ = decode(&rng.mutate(&good)[..], &mut Collect::default(), &|_| {}, &CancelToken::never());
        }
    }

    #[test]
    fn a_broken_pipe_stops_the_scan() {
        struct Closed(usize);
        impl Write for Closed {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                if self.0 == 0 {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                self.0 -= 1;
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let stop = CancelSource::default();
        let token = stop.next();
        let mut enc = Encoder::new(Closed(1), &stop).unwrap();
        enc.push(RawEntry { id: 1, parent: 5, name: &[1], size: None, modified: None, flags: 0 }, 0);
        assert!(token.is_cancelled());
        assert!(enc.finish(OUTCOME).is_err());
    }

    #[test]
    fn helper_arguments_are_strict() {
        let name = random_pipe_name().unwrap();
        assert!(valid_pipe_name(&name), "{name}");
        assert_ne!(name, random_pipe_name().unwrap());
        for bad in [
            r"\\server\pipe\fynder-mft-00000000000000000000000000000000",
            r"\\.\pipe\fynder-mft-0000000000000000000000000000000",
            r"\\.\pipe\fynder-mft-0000000000000000000000000000000G",
            r"\\.\pipe\fynder-mft-0000000000000000000000000000/..",
        ] {
            assert!(!valid_pipe_name(bad));
        }
        let run = |args: &[&str]| helper_main(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        for letters in ["", "1", "c", "CC", "C:", "C D", "\u{c9}"] {
            assert_eq!(run(&[letters, &name]), 2, "{letters:?}");
        }
        assert_eq!(run(&[]), 2);
        assert_eq!(run(&["C"]), 2);
        assert_eq!(run(&["C", &name, "x"]), 2);
        assert_eq!(run(&["C", r"C:\file"]), 2);
        assert_eq!(run(&["CD", &name]), 3, "no such pipe");
    }

    #[test]
    fn bad_volume_lists_never_start_a_helper() {
        for bad in [&[][..], &['1'], &['C', 'c'], &['C', ':']] {
            let result = Session::with_helper(bad, |_, _| unreachable!());
            assert_eq!(result.err().unwrap().kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        }
        let refused = Session::with_helper(&['C'], |_, _| Err(io::ErrorKind::PermissionDenied.into()));
        assert_eq!(refused.err().unwrap().kind(), io::ErrorKind::PermissionDenied);
    }

    /// This process, standing in for the helper in the peer checks.
    fn this_process() -> OwnedHandle {
        // SAFETY: opens our own process.
        let process = unsafe {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, GetCurrentProcessId())
        };
        own(process.unwrap())
    }

    /// A session whose helper is a thread of this process running `scan` instead of reading an MFT.
    fn session<F>(volumes: &[char], idle: Duration, scan: F) -> (Arc<Session>, JoinHandle<i32>)
    where
        F: Fn(char, &mut dyn RecordSink, &CancelToken) -> io::Result<ScanOutcome> + Send + Sync + 'static,
    {
        let mut helper = None;
        let session = Session::with_helper(volumes, |letters, base| {
            let (letters, base) = (letters.to_owned(), base.to_owned());
            helper = Some(std::thread::spawn(move || serve(&letters, &base, idle, scan)));
            Ok(this_process())
        })
        .unwrap();
        (Arc::new(session), helper.unwrap())
    }

    /// Far more than the pipe and write buffers hold, and past the decoder's cancel check.
    const MANY: u64 = 150_000;

    /// Pushes [`MANY`] entries whose ids carry the volume letter.
    fn fake_scan(letter: char, sink: &mut dyn RecordSink, cancel: &CancelToken) -> io::Result<ScanOutcome> {
        for i in 0..MANY {
            if cancel.is_cancelled() {
                return Ok(ScanOutcome { cursor: None, complete: false, skipped: 0 });
            }
            let id = u64::from(letter) << 32 | i;
            sink.push(RawEntry { id, parent: 5, name: &[1; 8], size: None, modified: None, flags: 0 }, 0);
        }
        Ok(OUTCOME)
    }

    /// For volumes that need not exist.
    fn all_open() -> io::Result<fn(FileId) -> Listing> {
        Ok(|_| Listing::Allowed)
    }

    /// Scans on its own thread and checks that only this volume's entries arrived.
    fn read_volume(session: &Arc<Session>, volume: char) -> JoinHandle<io::Result<(ScanOutcome, u64)>> {
        let session = session.clone();
        std::thread::spawn(move || {
            let mut got = Collect::default();
            let outcome =
                session.scan_checked(volume, &mut got, &|_| {}, &CancelToken::never(), all_open())?;
            let letter = u64::from(volume.to_ascii_uppercase());
            assert!(got.0.iter().all(|e| e.id >> 32 == letter));
            Ok((outcome, got.0.len() as u64))
        })
    }

    #[test]
    fn two_volumes_are_read_in_parallel() {
        let (session, helper) = session(&['c', 'D'], IDLE, fake_scan);
        let (c, d) = (read_volume(&session, 'C'), read_volume(&session, 'd'));
        assert_eq!(c.join().unwrap().unwrap(), (OUTCOME, MANY));
        assert_eq!(d.join().unwrap().unwrap(), (OUTCOME, MANY));
        assert_eq!(helper.join().unwrap(), 0);
    }

    #[test]
    fn folders_that_can_not_be_listed_are_marked() {
        fn scan(_: char, sink: &mut dyn RecordSink, _: &CancelToken) -> io::Result<ScanOutcome> {
            let mut push = |id, parent, flags, security| {
                let e = RawEntry { id, parent, name: &[1], size: None, modified: None, flags };
                sink.push(e, security);
            };
            push(30, 20, 0, 0);
            push(20, 10, flags::DIR, 7);
            push(21, 10, flags::DIR, 0);
            push(10, 5, flags::DIR, 6);
            Ok(OUTCOME)
        }
        let check = |id| if id == 10 { Listing::Allowed } else { Listing::Refused };
        let (c, helper) = session(&['C'], IDLE, scan);
        let mut got = Collect::default();
        let outcome = c.scan_checked('C', &mut got, &|_| {}, &CancelToken::never(), Ok(check)).unwrap();
        assert_eq!(outcome, ScanOutcome { skipped: OUTCOME.skipped + 2, ..OUTCOME });
        let marked = flags::DIR | flags::UNLISTED;
        let seen: Vec<_> = got.0.iter().map(|e| (e.id, e.flags)).collect();
        assert_eq!(seen, [(30, 0), (20, marked), (21, marked), (10, flags::DIR)]);
        assert_eq!(helper.join().unwrap(), 0);

        // A volume whose root can not be opened gives nothing at all.
        let (c, helper) = session(&['C'], IDLE, scan);
        let mut got = Collect::default();
        let refused: io::Result<fn(FileId) -> Listing> = Err(io::ErrorKind::PermissionDenied.into());
        let result = c.scan_checked('C', &mut got, &|_| {}, &CancelToken::never(), refused);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(got.0.is_empty());
        drop(c);
        helper.join().unwrap();
    }

    #[test]
    fn a_writable_folder_far_up_leaves_the_exe_unprotected() {
        let exe = Path::new(r"D:\apps\tools\fynder\fynder.exe");
        assert!(protected_by(exe, |_, _| false));
        for up in [r"D:\apps\tools", r"D:\apps", r"D:\"] {
            // DELETE_CHILD alone
            assert!(!protected_by(exe, |p, rights| p == Path::new(up) && rights.contains(&0x40)), "{up}");
        }
    }

    #[test]
    fn exe_protection_and_drive() {
        let folder = std::env::temp_dir().join(format!("fynder-exe-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("x.exe");
        std::fs::write(&exe, b"x").unwrap();
        let (protected, fixed) = (is_protected(&exe), on_fixed_drive(&exe));
        let left: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
        let content = std::fs::read(&exe).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(!protected && fixed);
        assert_eq!((left, content), (vec!["x.exe".into()], b"x".to_vec()), "nothing was changed");
        if !super::super::is_elevated() {
            assert!(is_protected(Path::new(r"C:\Windows\System32\notepad.exe")));
        }
        assert!(!is_protected(Path::new(r"C:\no\such\file.exe")), "unknown is not protected");
        assert!(!on_fixed_drive(Path::new(r"C:\no\such\file.exe")));
    }

    #[test]
    fn a_small_volume_read_late_is_complete() {
        let (session, helper) = session(&['C'], IDLE, |_, _, _| Ok(OUTCOME));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(read_volume(&session, 'C').join().unwrap().unwrap(), (OUTCOME, 0));
        assert_eq!(helper.join().unwrap(), 0);
    }

    #[test]
    fn cancelling_one_volume_leaves_the_other() {
        let (session, helper) = session(&['C', 'D'], IDLE, fake_scan);
        let d = read_volume(&session, 'D');
        let stop = CancelSource::default();
        let token = stop.next();
        let progress = |_| {
            stop.next();
        };
        let outcome =
            session.scan_checked('C', &mut Collect::default(), &progress, &token, all_open()).unwrap();
        assert!(!outcome.complete && outcome.cursor.is_none());
        assert_eq!(d.join().unwrap().unwrap(), (OUTCOME, MANY));
        // the helper's C thread saw the closed pipe
        assert_eq!(helper.join().unwrap(), 5);
    }

    #[test]
    fn a_volume_that_dies_midway_is_an_error() {
        let (session, helper) = session(&['C', 'D'], IDLE, |letter, sink, cancel| {
            if letter == 'C' {
                sink.push(RawEntry { id: 1, parent: 5, name: &[1], size: None, modified: None, flags: 0 }, 0);
                return Err(io::Error::other("disk gone"));
            }
            fake_scan(letter, sink, cancel)
        });
        let (c, d) = (read_volume(&session, 'C'), read_volume(&session, 'D'));
        assert_eq!(c.join().unwrap().unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(d.join().unwrap().unwrap(), (OUTCOME, MANY));
        assert_eq!(helper.join().unwrap(), 5);
    }

    #[test]
    fn a_helper_that_dies_before_connecting_is_an_error() {
        // a signalled event waits like an exited process
        let session = Session::with_helper(&['C'], |_, _| {
            let dead = event()?;
            // SAFETY: our own event handle.
            unsafe { SetEvent(handle(&dead)) }.map_err(win)?;
            Ok(dead)
        })
        .unwrap();
        let result = session.scan('C', &mut Collect::default(), &|_| {}, &CancelToken::never());
        assert!(result.is_err());
    }

    #[test]
    fn only_announced_volumes_are_read_and_only_once() {
        let (session, helper) = session(&['C'], IDLE, |_, _, _| Ok(OUTCOME));
        let kind = |volume| read_volume(&session, volume).join().unwrap().unwrap_err().kind();
        assert_eq!(kind('D'), io::ErrorKind::InvalidInput);
        read_volume(&session, 'C').join().unwrap().unwrap();
        assert_eq!(kind('C'), io::ErrorKind::InvalidInput);
        assert_eq!(helper.join().unwrap(), 0);
    }

    #[test]
    fn dropping_the_session_ends_the_helper() {
        let (session, helper) = session(&['C', 'D'], IDLE, fake_scan);
        drop(session);
        // 3: dropped before that thread connected, 5: after
        assert!(matches!(helper.join().unwrap(), 3 | 5));
    }

    #[test]
    fn a_helper_that_is_not_read_gives_up() {
        let (session, helper) = session(&['C'], Duration::from_millis(100), fake_scan);
        assert_eq!(helper.join().unwrap(), 6);
        drop(session);
    }

    /// The server side of one volume, with damaged streams from a writer that then goes away.
    #[test]
    fn receives_and_rejects_streams_over_the_pipe() {
        let me = this_process();
        let good = stream(OUTCOME);
        let mut corrupted = good.clone();
        corrupted[0] = b'X';
        let truncated = good[..good.len() - 1].to_vec();
        for (delay, bytes, ok) in
            [(0, good.clone(), true), (100, good, true), (50, corrupted, false), (50, truncated, false)]
        {
            let name = random_pipe_name().unwrap();
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let pipe = create_pipe(&wide).unwrap();
            let connect =
                move || OpenOptions::new().write(true).security_qos_flags(0x0001_0000).open(&name).unwrap();
            // connected before the server waits, and while it waits
            let early = (delay == 0).then(&connect);
            let writer = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(delay));
                early.unwrap_or_else(connect).write_all(&bytes).unwrap();
            });
            let mut got = Collect::default();
            let outcome = receive(&pipe, &me, &mut got, &|_| {}, &CancelToken::never());
            match outcome {
                Ok(outcome) if ok => assert_eq!((outcome, got.0), (OUTCOME, entries())),
                other => assert!(!ok && other.is_err(), "{other:?}"),
            }
            writer.join().unwrap();
        }
    }

    #[test]
    fn pipe_has_a_single_instance() {
        let name: Vec<u16> = random_pipe_name().unwrap().encode_utf16().chain([0]).collect();
        let _first = create_pipe(&name).unwrap();
        assert!(create_pipe(&name).is_err());
    }
}
