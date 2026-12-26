//! Turns drives and extra folders into index providers.
use index_engine::provider::{
    Change, Cursor, EntrySink, Exclusions, FileId, PollOutcome, Provider, ScanOutcome, VolumeInfo,
};
use search_core::CancelToken;
use std::io;
use std::time::Duration;
use windows_platform::fs::{self, ChangeStream, Composite, WalkOptions, WalkProvider};
use windows_platform::ntfs::journal::Journal;

/// Changes from the NTFS change journal.
struct JournalStream {
    root: String,
    journal: Option<Journal>,
}

impl JournalStream {
    /// Opened late and again after the volume was away.
    fn journal(&mut self) -> io::Result<&mut Journal> {
        if self.journal.is_none() {
            self.journal = Some(Journal::open(&self.root)?);
        }
        self.journal.as_mut().ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

impl ChangeStream for JournalStream {
    fn head(&mut self) -> io::Result<Option<Cursor>> {
        let head = self.journal()?.head();
        if head.is_err() {
            self.journal = None;
        }
        head.map(Some)
    }

    fn poll(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome> {
        let outcome = match self.journal() {
            Ok(journal) => journal.poll(cursor, out, timeout, cancel),
            Err(e) => {
                let there = std::path::Path::new(&format!("{}\\", self.root)).exists();
                return if there { Err(e) } else { Ok(PollOutcome::Offline) };
            }
        };
        if !matches!(outcome, Ok(PollOutcome::Ok)) {
            self.journal = None;
        }
        outcome
    }
}

/// Walk for the scan, journal for what happens afterwards.
struct NtfsProvider {
    inner: Composite<JournalStream>,
    exclusions: Exclusions,
}

impl Provider for NtfsProvider {
    fn info(&self) -> &VolumeInfo {
        self.inner.info()
    }
    fn quiet(&mut self, checking_only: bool) {
        self.inner.quiet(checking_only);
    }
    fn scan(
        &mut self,
        sink: &mut dyn EntrySink,
        progress: &dyn Fn(u64),
        cancel: &CancelToken,
    ) -> io::Result<ScanOutcome> {
        self.inner.scan(sink, progress, cancel)
    }
    fn poll(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome> {
        self.inner.poll(cursor, out, timeout, cancel)
    }
    fn scan_folder(
        &mut self,
        path: &[u16],
        id: FileId,
        sink: &mut dyn EntrySink,
        cancel: &CancelToken,
    ) -> io::Result<()> {
        let options = WalkOptions { exclusions: &self.exclusions, ..Default::default() };
        fs::walk_folder(self.inner.info(), path, id, &options, sink, cancel).map(|_| ())
    }
}

/// The best provider for a volume: the journal where NTFS has one, otherwise a folder watcher.
pub fn provider(info: VolumeInfo, exclusions: Exclusions) -> Box<dyn Provider> {
    if info.is_drive() && !info.network && info.file_system.eq_ignore_ascii_case("NTFS") {
        let usable = Journal::open(&info.root).and_then(|j| j.head().map(|_| j));
        if let Ok(journal) = usable {
            let stream = JournalStream { root: info.root.clone(), journal: Some(journal) };
            return Box::new(NtfsProvider {
                inner: Composite::with_stream(info, exclusions.clone(), stream),
                exclusions,
            });
        }
    }
    Box::new(WalkProvider::new(info, exclusions))
}

/// A provider whose scans always run as background work, as the checks do: low I/O and CPU priority,
/// and it waits for the full scans of its disk. Used for folders the user stayed in.
struct Background(Box<dyn Provider>);

impl Provider for Background {
    fn info(&self) -> &VolumeInfo {
        self.0.info()
    }
    fn quiet(&mut self, _checking_only: bool) {
        // The engine tells this for a scan that compares; a first scan is background work too.
        self.0.quiet(true);
    }
    fn scan(
        &mut self,
        sink: &mut dyn EntrySink,
        progress: &dyn Fn(u64),
        cancel: &CancelToken,
    ) -> io::Result<ScanOutcome> {
        self.0.scan(sink, progress, cancel)
    }
    fn poll(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome> {
        self.0.poll(cursor, out, timeout, cancel)
    }
    fn scan_folder(
        &mut self,
        path: &[u16],
        id: FileId,
        sink: &mut dyn EntrySink,
        cancel: &CancelToken,
    ) -> io::Result<()> {
        self.0.scan_folder(path, id, sink, cancel)
    }
}

/// Wraps `provider` so that its scans run in the background.
pub fn background(provider: Box<dyn Provider>) -> Box<dyn Provider> {
    Box::new(Background(provider))
}
