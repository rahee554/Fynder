//! One worker thread for everything that can block on another process.
use super::shell_windows::{self as shell, ExplorerWindow, NavigateMethod};
use super::{dialogs, paths};
use crate::events::RawHwnd;
use crossbeam_channel::{bounded, Sender};
use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

const TIMEOUT: Duration = Duration::from_secs(1);
/// For everything that changes a window. Explorer can need seconds for a folder on a slow disk, and a
/// dialog waits for the user to release modifier keys.
const ACTION_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerError {
    /// No answer in time. An action was started and may still finish.
    Timeout,
    /// No time was left to start the action. Nothing was changed and nothing will be.
    NotStarted,
    /// No such window, folder or item.
    NotFound,
    /// The window cannot do this safely.
    Unsupported,
    /// HRESULT from Windows.
    Os(i32),
}

impl fmt::Display for ExplorerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => f.write_str("Explorer did not answer in time"),
            Self::NotStarted => f.write_str("Explorer is busy, nothing was changed"),
            Self::NotFound => f.write_str("window, folder or item not found"),
            Self::Unsupported => f.write_str("not supported for this window"),
            Self::Os(code) => write!(f, "Windows error 0x{code:08X}"),
        }
    }
}

impl std::error::Error for ExplorerError {}

impl From<windows::core::Error> for ExplorerError {
    fn from(error: windows::core::Error) -> Self {
        Self::Os(error.code().0)
    }
}

pub type Result<T> = std::result::Result<T, ExplorerError>;

/// Settles whether an action takes place: either the worker begins it or the caller gives up on it, never
/// both. So the caller may try something else after [`ExplorerError::NotStarted`].
#[derive(Clone, Default)]
pub struct Start(Arc<AtomicU8>);

impl Start {
    const BEGUN: u8 = 1;
    const GIVEN_UP: u8 = 2;

    /// The worker calls this before it changes anything, as often as it likes.
    pub fn begin(&self) -> Result<()> {
        match self.0.compare_exchange(0, Self::BEGUN, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) | Err(Self::BEGUN) => Ok(()),
            Err(_) => Err(ExplorerError::NotStarted),
        }
    }

    fn give_up(&self) -> ExplorerError {
        match self.0.compare_exchange(0, Self::GIVEN_UP, Ordering::AcqRel, Ordering::Acquire) {
            Err(Self::BEGUN) => ExplorerError::Timeout,
            _ => ExplorerError::NotStarted,
        }
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// Handle to the worker. Every call returns within its timeout, also when Explorer is hung; a job
/// whose caller has given up is dropped instead of run late.
#[derive(Clone)]
pub struct ExplorerService {
    jobs: Sender<(Instant, Job)>,
}

/// COM for the duration of one job, so the idle thread has no apartment that would need pumping.
struct Apartment(bool);

impl Apartment {
    fn enter() -> Self {
        // SAFETY: balanced by `drop` on the same thread when it succeeds.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful CoInitializeEx above.
            unsafe { CoUninitialize() }
        }
    }
}

impl ExplorerService {
    pub fn start() -> std::io::Result<Self> {
        let (jobs, queue) = bounded::<(Instant, Job)>(8);
        std::thread::Builder::new().name("explorer".into()).spawn(move || {
            for (deadline, job) in queue {
                if Instant::now() < deadline {
                    let _com = Apartment::enter();
                    job();
                }
            }
        })?;
        Ok(Self { jobs })
    }

    fn call<T: Send + 'static>(
        &self,
        timeout: Duration,
        run: impl FnOnce(Instant) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let deadline = Instant::now() + timeout;
        let (reply, result) = bounded(1);
        let job: Job = Box::new(move || {
            let _ = reply.send(run(deadline));
        });
        self.jobs.try_send((deadline, job)).map_err(|_| ExplorerError::Timeout)?;
        result.recv_deadline(deadline).unwrap_or(Err(ExplorerError::Timeout))
    }

    /// Like `call`, for something that changes a window. The callers below look at the disk first, on
    /// their own thread: a disk that wakes up takes seconds and must neither use up the time nor hold up
    /// the worker.
    fn act<T: Send + 'static>(
        &self,
        timeout: Duration,
        run: impl FnOnce(&Start, Instant) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let start = Start::default();
        let worker = start.clone();
        match self.call(timeout, move |deadline| run(&worker, deadline)) {
            Err(ExplorerError::Timeout) => Err(start.give_up()),
            other => other,
        }
    }

    /// Folder of the visible tab; `None` for This PC, libraries and other virtual folders.
    pub fn active_folder(&self, hwnd: RawHwnd) -> Result<Option<String>> {
        self.call(TIMEOUT, move |_| shell::active_folder(hwnd))
    }

    /// All tabs of all Explorer windows, front window first, its visible tab first.
    pub fn list(&self) -> Result<Vec<ExplorerWindow>> {
        self.call(TIMEOUT, |_| shell::list())
    }

    /// Folder of the frontmost Explorer window that shows a filesystem folder (for Ctrl+G).
    pub fn last_active_folder(&self) -> Result<Option<String>> {
        self.call(TIMEOUT, |_| Ok(dialogs::dialog_targets(&shell::list()?).into_iter().next()))
    }

    /// Folders for the Quick Switch menu, most recent first.
    pub fn dialog_targets(&self) -> Result<Vec<String>> {
        self.call(TIMEOUT, |_| Ok(dialogs::dialog_targets(&shell::list()?)))
    }

    /// Navigates the visible tab of `hwnd` and focuses its file list.
    pub fn navigate(&self, hwnd: RawHwnd, folder: &str) -> Result<NavigateMethod> {
        let folder = shell::directory(folder)?;
        self.act(ACTION_TIMEOUT, move |start, deadline| shell::navigate(hwnd, &folder, start, deadline))
    }

    /// Selects, shows and focuses `path` in `hwnd`, navigating to its parent first if needed.
    pub fn select(&self, hwnd: RawHwnd, path: &str) -> Result<()> {
        let (parent, path) = shell::item(path)?;
        self.act(ACTION_TIMEOUT, move |start, deadline| shell::select(hwnd, &parent, &path, start, deadline))
    }

    pub fn selected_items(&self, hwnd: RawHwnd) -> Result<Vec<String>> {
        self.call(TIMEOUT, move |_| shell::selected_items(hwnd))
    }

    /// Shows `path` selected in an Explorer window, reusing one already on its folder.
    pub fn reveal(&self, path: &str) -> Result<()> {
        let (parent, path) = shell::item(path)?;
        self.act(ACTION_TIMEOUT, move |start, deadline| shell::reveal(&parent, &path, start, deadline))
    }

    pub fn navigate_dialog(&self, hwnd: RawHwnd, folder: &str) -> Result<()> {
        let folder = shell::directory(folder)?;
        self.act(ACTION_TIMEOUT, move |start, _| dialogs::navigate_dialog(hwnd, &folder, start))
    }

    pub fn pick_file(&self, hwnd: RawHwnd, path: &str) -> Result<()> {
        shell::directory(&paths::split(path).ok_or(ExplorerError::NotFound)?.0)?;
        let path = path.to_owned();
        self.act(ACTION_TIMEOUT, move |start, deadline| dialogs::pick_file(hwnd, &path, start, deadline))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_folder_never_reaches_the_worker() {
        let service = ExplorerService::start().expect("thread");
        let busy = service.clone();
        let pause = Duration::from_millis(400);
        let hung = std::thread::spawn(move || {
            busy.call(pause * 2, move |_| {
                std::thread::sleep(pause);
                Ok(())
            })
        });
        std::thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        let missing = r"C:\fynder-no-such-folder\x";
        assert_eq!(service.navigate(0, missing), Err(ExplorerError::NotFound));
        assert_eq!(service.navigate_dialog(0, missing), Err(ExplorerError::NotFound));
        assert_eq!(service.pick_file(0, missing), Err(ExplorerError::NotFound));
        assert_eq!(service.select(0, missing), Err(ExplorerError::NotFound));
        assert_eq!(service.reveal(missing), Err(ExplorerError::NotFound));
        assert!(start.elapsed() < Duration::from_millis(300), "did not wait for the worker");
        assert_eq!(hung.join().ok(), Some(Ok(())));
    }

    #[test]
    fn hung_worker_times_out_and_stale_jobs_are_dropped() {
        let service = ExplorerService::start().expect("thread");
        let short = Duration::from_millis(50);
        let (ran, seen) = bounded(1);
        let start = Instant::now();
        let slow = service.call(short, |_| {
            std::thread::sleep(Duration::from_millis(200));
            Ok(())
        });
        let queued = service.call(short, move |_| {
            let _ = ran.send(());
            Ok(())
        });
        assert_eq!(slow, Err(ExplorerError::Timeout));
        assert_eq!(queued, Err(ExplorerError::Timeout));
        assert!(start.elapsed() < Duration::from_millis(190));
        assert_eq!(service.call(TIMEOUT, |_| Ok(7)), Ok(7));
        assert!(seen.try_recv().is_err());
    }

    #[test]
    fn an_action_is_begun_or_given_up_never_both() {
        let service = ExplorerService::start().expect("thread");
        let short = Duration::from_millis(50);
        let slow = Duration::from_millis(150);
        let begun = service.act(short, move |start, _| {
            start.begin()?;
            std::thread::sleep(slow);
            start.begin()
        });
        assert_eq!(begun, Err(ExplorerError::Timeout));
        let (told, seen) = bounded(1);
        let late = service.act(slow + slow, move |start, _| {
            std::thread::sleep(slow * 3);
            let _ = told.send(start.begin());
            Ok(())
        });
        assert_eq!(late, Err(ExplorerError::NotStarted));
        assert_eq!(seen.recv(), Ok(Err(ExplorerError::NotStarted)));
    }
}
