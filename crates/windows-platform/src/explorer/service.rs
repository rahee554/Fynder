//! One worker thread for everything that can block on another process.
use super::shell_windows::{self as shell, ExplorerWindow, NavigateMethod};
use super::{dialogs, paths};
use crate::events::RawHwnd;
use crossbeam_channel::{bounded, Sender};
use std::fmt;
use std::time::{Duration, Instant};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

const TIMEOUT: Duration = Duration::from_secs(1);
/// Dialog navigation waits for the address edit and for the user to release modifier keys.
const DIALOG_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerError {
    Timeout,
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

/// Nothing may be started for a caller who has given up: it would happen out of the blue.
pub(super) fn in_time(deadline: Instant) -> Result<()> {
    if Instant::now() < deadline {
        Ok(())
    } else {
        Err(ExplorerError::Timeout)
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

    /// Navigates the visible tab of `hwnd` and focuses its file list. `Ok` once it is on its way.
    ///
    /// This and the calls below first look at the disk, on the thread of the caller: a disk that wakes
    /// up takes seconds and must neither use up the timeout nor hold up the worker.
    pub fn navigate(&self, hwnd: RawHwnd, folder: &str) -> Result<NavigateMethod> {
        let folder = shell::directory(folder)?;
        self.call(TIMEOUT, move |deadline| shell::navigate(hwnd, &folder, deadline))
    }

    /// Selects, shows and focuses `path` in `hwnd`, navigating to its parent first if needed.
    pub fn select(&self, hwnd: RawHwnd, path: &str) -> Result<()> {
        let (parent, path) = shell::item(path)?;
        self.call(TIMEOUT, move |deadline| shell::select(hwnd, &parent, &path, deadline))
    }

    pub fn selected_items(&self, hwnd: RawHwnd) -> Result<Vec<String>> {
        self.call(TIMEOUT, move |_| shell::selected_items(hwnd))
    }

    /// Shows `path` selected in an Explorer window, reusing one already on its folder.
    pub fn reveal(&self, path: &str) -> Result<()> {
        let (parent, path) = shell::item(path)?;
        self.call(TIMEOUT, move |deadline| shell::reveal(&parent, &path, deadline))
    }

    pub fn navigate_dialog(&self, hwnd: RawHwnd, folder: &str) -> Result<()> {
        let folder = shell::directory(folder)?;
        self.call(DIALOG_TIMEOUT, move |deadline| dialogs::navigate_dialog(hwnd, &folder, deadline))
    }

    pub fn pick_file(&self, hwnd: RawHwnd, path: &str) -> Result<()> {
        let (parent, leaf) = paths::split(path).ok_or(ExplorerError::NotFound)?;
        let parent = shell::directory(&parent)?;
        self.call(DIALOG_TIMEOUT, move |deadline| dialogs::pick_file(hwnd, &parent, &leaf, deadline))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_folder_never_reaches_the_worker() {
        let service = ExplorerService::start().expect("thread");
        let busy = service.clone();
        let hung = std::thread::spawn(move || {
            busy.call(Duration::from_millis(400), |_| {
                std::thread::sleep(Duration::from_millis(400));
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
        let _ = hung.join();
    }

    #[test]
    fn a_late_job_starts_nothing() {
        assert_eq!(in_time(Instant::now() + TIMEOUT), Ok(()));
        let late = Instant::now();
        assert_eq!(in_time(late), Err(ExplorerError::Timeout));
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
}
