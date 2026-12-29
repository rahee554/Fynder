//! One instance per user session. A second start hands its arguments to the first and exits.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::core::{Error, Result, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, E_FAIL, E_INVALIDARG, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::Security::{GetLengthSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG,
    WM_COPYDATA,
};

/// "SFA1": marks our argument payload.
const TAG: usize = 0x5346_4131;
const MAX_BYTES: usize = 32 * 1024;
const MAX_ARGS: usize = 64;

static PROFILE: AtomicU64 = AtomicU64::new(0);

/// Instances with different profile names run side by side. Call before `acquire`; without a call
/// there is one instance per user.
pub fn set_profile(name: &str) {
    PROFILE.store(fnv(name.as_bytes()), Ordering::Relaxed);
}

/// Holds the instance mutex; keep it alive for the life of the process.
#[derive(Debug)]
pub struct InstanceGuard(HANDLE);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: created in `acquire`, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[derive(Debug)]
pub enum Instance {
    /// This process is the one; go on and call `input::start`.
    Primary(InstanceGuard),
    /// The arguments were delivered to the running instance; exit.
    Forwarded,
}

/// `args` are passed to the running instance, if there is one. Errors if one exists but does not
/// accept them, or the arguments are too large.
pub fn acquire(args: &[String]) -> Result<Instance> {
    let name = format!("Local\\Fynder-{:016x}", user_hash()?);
    acquire_within(&name, WAIT, || forward(args))
}

/// How long to wait for another copy that is still starting or already ending.
const WAIT: Duration = Duration::from_secs(8);

/// How long a copy that was asked to quit may take to save what it has.
const QUIT_WAIT: Duration = Duration::from_secs(20);

/// Follows `--quit` when another copy asks: a file operation that runs is not to be cut off. Copies up to
/// 0.5.5 do not know it and quit.
pub const IF_IDLE: &str = "--if-idle";

/// The copy that is started is the one the user gets: a running copy of another file, such as an older
/// portable one after an installation, is asked to quit, so that this one can go on with the same data.
/// A running copy of the same file stays and gets the arguments from `acquire` as usual.
pub fn take_over() -> Result<()> {
    let class = super::wide(&window_class()?);
    // SAFETY: the class name outlives the call.
    let Ok(other) = (unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }) else {
        return Ok(());
    };
    let mut pid = 0;
    // SAFETY: `pid` outlives the call.
    unsafe { GetWindowThreadProcessId(other, Some(&mut pid)) };
    let theirs = super::hook::process_path(pid);
    // Both from Windows in the same way: this one may have been started by a short path.
    let ours = super::hook::process_path(std::process::id());
    if !other_file(theirs.as_deref(), ours.as_deref()) {
        return Ok(());
    }
    // It may be ending already and take no orders any more. What counts is that it ends.
    let _ = forward(&["--quit".to_string(), IF_IDLE.to_string()]);
    let name = format!("Local\\Fynder-{:016x}", user_hash()?);
    wait_for_end(&name, QUIT_WAIT)
}

/// A program that can not be asked for its path is left alone.
fn other_file(theirs: Option<&str>, ours: Option<&str>) -> bool {
    matches!((theirs, ours), (Some(t), Some(o)) if t.to_lowercase() != o.to_lowercase())
}

/// Until the mutex is gone. The window may be there a little longer than the program takes orders, so
/// nothing may be sent to it before that.
fn wait_for_end(name: &str, wait: Duration) -> Result<()> {
    let until = Instant::now() + wait;
    while create_mutex(name)?.1 {
        if Instant::now() >= until {
            return Err(Error::new(E_FAIL, "Another Fynder is running and did not close"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// `deliver` is false while the other copy has no window to take the arguments.
fn acquire_within(name: &str, wait: Duration, mut deliver: impl FnMut() -> Result<bool>) -> Result<Instance> {
    let until = Instant::now() + wait;
    loop {
        let (guard, exists) = create_mutex(name)?;
        if !exists {
            return Ok(Instance::Primary(guard));
        }
        // Our handle must not keep the mutex of a copy that is ending alive.
        drop(guard);
        if deliver()? {
            return Ok(Instance::Forwarded);
        }
        if Instant::now() >= until {
            return Err(Error::new(E_FAIL, "Fynder is already running but does not answer"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The mutex, and whether it already existed.
fn create_mutex(name: &str) -> Result<(InstanceGuard, bool)> {
    let name = super::wide(name);
    // SAFETY: the name is NUL-terminated and outlives the call.
    let mutex = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr()))? };
    // Must be read before any other call can overwrite it.
    let exists = Error::from_thread().code() == ERROR_ALREADY_EXISTS.to_hresult();
    Ok((InstanceGuard(mutex), exists))
}

pub(super) fn window_class() -> Result<String> {
    Ok(format!("FynderInput-{:016x}", user_hash()?))
}

fn forward(args: &[String]) -> Result<bool> {
    let payload = encode(args).ok_or_else(|| Error::from(E_INVALIDARG))?;
    let class = super::wide(&window_class()?);
    // SAFETY: the class name outlives the call.
    let Ok(target) = (unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }) else {
        return Ok(false);
    };
    let data =
        COPYDATASTRUCT { dwData: TAG, cbData: payload.len() as u32, lpData: payload.as_ptr() as *mut _ };
    // The receiver reads the sender's session from a window it owns. A hidden message window of a
    // built-in class is enough.
    let own = SenderWindow::new()?;
    let mut answer = 0;
    // SAFETY: `data` and `payload` outlive the synchronous send.
    let sent = unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(target, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        SendMessageTimeoutW(
            target,
            WM_COPYDATA,
            WPARAM(own.0 .0 as usize),
            LPARAM(&data as *const _ as isize),
            SMTO_ABORTIFHUNG,
            2000,
            Some(&mut answer),
        )
    };
    if sent.0 == 0 || answer != 1 {
        return Err(E_FAIL.into());
    }
    Ok(true)
}

struct SenderWindow(HWND);

impl SenderWindow {
    fn new() -> Result<Self> {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
        };
        // SAFETY: a message-only window of the system "Static" class, destroyed on drop.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("Static"),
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
        };
        Ok(Self(window))
    }
}

impl Drop for SenderWindow {
    fn drop(&mut self) {
        // SAFETY: created by `new` on this thread.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0) };
    }
}

/// Validates a `WM_COPYDATA` message: our tag, bounded, well formed, from this session. The strings
/// are still untrusted input for the app.
///
/// # Safety
/// `data.lpData` must be readable for `data.cbData` bytes, as the system guarantees for a received
/// message.
pub(super) unsafe fn receive(sender: HWND, data: &COPYDATASTRUCT) -> Option<Vec<String>> {
    let len = data.cbData as usize;
    if data.dwData != TAG || data.lpData.is_null() || len > MAX_BYTES {
        return None;
    }
    let (mut pid, mut theirs, mut ours) = (0, 0, 0);
    // SAFETY: out parameters are locals.
    unsafe {
        if GetWindowThreadProcessId(sender, Some(&mut pid)) == 0 {
            return None;
        }
        ProcessIdToSessionId(pid, &mut theirs).ok()?;
        ProcessIdToSessionId(GetCurrentProcessId(), &mut ours).ok()?;
    }
    if theirs != ours {
        return None;
    }
    // SAFETY: the caller's guarantee.
    decode(unsafe { std::slice::from_raw_parts(data.lpData.cast::<u8>(), len) })
}

/// Each argument as a little-endian u32 byte length and UTF-8 bytes.
fn encode(args: &[String]) -> Option<Vec<u8>> {
    if args.len() > MAX_ARGS {
        return None;
    }
    let mut out = Vec::new();
    for arg in args {
        out.extend_from_slice(&u32::try_from(arg.len()).ok()?.to_le_bytes());
        out.extend_from_slice(arg.as_bytes());
        if out.len() > MAX_BYTES {
            return None;
        }
    }
    Some(out)
}

fn decode(mut bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let mut args = Vec::new();
    while !bytes.is_empty() {
        let (len, rest) = bytes.split_first_chunk::<4>()?;
        let len = usize::try_from(u32::from_le_bytes(*len)).ok()?;
        if len > rest.len() || args.len() == MAX_ARGS {
            return None;
        }
        let (text, rest) = rest.split_at(len);
        let text = std::str::from_utf8(text).ok()?;
        if text.contains('\0') {
            return None;
        }
        args.push(text.to_owned());
        bytes = rest;
    }
    Some(args)
}

/// Stable per-user number for object names; not a secret.
fn user_hash() -> Result<u64> {
    let mut token = HANDLE::default();
    // SAFETY: the token handle is closed below.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)? };
    // u64 elements keep TOKEN_USER aligned.
    let mut buffer = [0u64; 32];
    let mut used = 0;
    // SAFETY: the buffer is passed with its size in bytes.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut used,
        )
    };
    // SAFETY: opened above, closed once.
    let _ = unsafe { CloseHandle(token) };
    read?;
    // SAFETY: on success the buffer starts with a TOKEN_USER whose SID points into the buffer.
    let sid = unsafe {
        let sid = (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        std::slice::from_raw_parts(sid.0.cast::<u8>(), GetLengthSid(sid) as usize)
    };
    Ok(fnv(sid) ^ PROFILE.load(Ordering::Relaxed))
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &b| (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_round_trip() {
        let args = vec!["--open".into(), String::new(), "C:\\a b\\\u{e9}".into()];
        assert_eq!(decode(&encode(&args).unwrap()), Some(args));
        assert_eq!(decode(&[]), Some(vec![]));
    }

    #[test]
    fn bad_payloads_are_rejected() {
        assert_eq!(decode(&[1, 0, 0]), None);
        assert_eq!(decode(&[5, 0, 0, 0, b'a']), None);
        assert_eq!(decode(&[0xFF, 0xFF, 0xFF, 0xFF]), None);
        assert_eq!(decode(&[1, 0, 0, 0, 0xFF]), None);
        assert_eq!(decode(&[1, 0, 0, 0, 0]), None);
        assert_eq!(decode(&vec![0; MAX_BYTES + 4]), None);
        assert_eq!(decode(&vec![0; (MAX_ARGS + 1) * 4]), None);
        assert_eq!(encode(&vec![String::new(); MAX_ARGS + 1]), None);
        assert_eq!(encode(&["a".repeat(MAX_BYTES)]), None);
    }

    #[test]
    fn second_mutex_of_a_name_is_seen_as_existing() {
        let name = format!("Local\\Fynder-test-{}", std::process::id());
        let (first, existed) = create_mutex(&name).unwrap();
        assert!(!existed);
        assert!(create_mutex(&name).unwrap().1);
        drop(first);
        assert!(!create_mutex(&name).unwrap().1);
    }

    #[test]
    fn a_start_waits_for_a_copy_that_is_ending() {
        let name = format!("Local\\Fynder-test-ending-{}", std::process::id());
        let mut old = Some(create_mutex(&name).unwrap().0);
        let mut asked = 0;
        // The old copy has no window any more and goes away a little later.
        let got = acquire_within(&name, Duration::from_secs(5), || {
            asked += 1;
            if asked == 3 {
                old = None;
            }
            Ok(false)
        });
        assert!(matches!(got, Ok(Instance::Primary(_))));
        assert_eq!(asked, 3);
    }

    #[test]
    fn a_start_gives_up_on_a_copy_that_never_answers() {
        let name = format!("Local\\Fynder-test-stuck-{}", std::process::id());
        let _old = create_mutex(&name).unwrap();
        assert!(acquire_within(&name, Duration::from_millis(100), || Ok(false)).is_err());
        assert!(matches!(acquire_within(&name, Duration::ZERO, || Ok(true)), Ok(Instance::Forwarded)));
    }

    #[test]
    fn only_a_copy_of_another_file_has_to_go() {
        let installed = Some(r"C:\Program Files\Fynder\fynder.exe");
        assert!(other_file(Some(r"D:\Tools\fynder.exe"), installed));
        assert!(!other_file(Some(r"c:\program files\fynder\FYNDER.EXE"), installed));
        assert!(!other_file(None, installed) && !other_file(installed, None));
    }

    #[test]
    fn taking_over_waits_until_the_other_copy_is_gone() {
        let name = format!("Local\\Fynder-test-over-{}", std::process::id());
        let old = create_mutex(&name).unwrap().0;
        assert!(wait_for_end(&name, Duration::from_millis(100)).is_err());
        drop(old);
        assert!(wait_for_end(&name, Duration::ZERO).is_ok());
    }

    #[test]
    fn user_hash_is_stable() {
        assert_eq!(user_hash().unwrap(), user_hash().unwrap());
    }

    /// Manual: run twice at once; the second must report Forwarded while the first runs
    /// `input::start` and receives `SecondInstance`.
    #[test]
    #[ignore = "creates the per-user mutex of a real running app"]
    fn manual_instance() {
        let args = vec!["--hello".to_string()];
        match acquire(&args).expect("acquire") {
            Instance::Forwarded => println!("forwarded"),
            Instance::Primary(_guard) => {
                let (sender, receiver) = crossbeam_channel::unbounded();
                let controller = crate::input::start(Default::default(), sender, || {}).unwrap();
                println!("primary; start a second copy of this test within 60 s");
                println!("{:?}", receiver.recv_timeout(std::time::Duration::from_secs(60)));
                controller.shutdown();
            }
        }
    }
}
