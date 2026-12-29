//! A volume's provider: walk for the scan, plus a change stream for what happens afterwards.
use std::io;
use std::time::Duration;

use index_engine::provider::{
    Change, Cursor, EntrySink, Exclusions, FileId, PollOutcome, Provider, ScanOutcome, VolumeInfo,
};
use search_core::CancelToken;

use super::disk::{self, DISKS};
use super::walk::{self, Method, WalkOptions};
use super::watch::Watcher;

/// Source of changes after a scan: a directory watcher or the NTFS journal.
pub trait ChangeStream: Send {
    /// Called right before a scan. Every change made from now on must come out of `poll`.
    /// `None`: nothing to persist; a restart needs a new scan.
    fn head(&mut self) -> io::Result<Option<Cursor>>;

    /// As [`Provider::poll`].
    fn poll(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome>;

    /// Called every few milliseconds during a scan, for streams that must be drained.
    fn pump(&mut self) {}
}

/// Takes the stream's head, walks, then polls the stream.
pub struct Composite<S> {
    info: VolumeInfo,
    exclusions: Exclusions,
    stream: S,
    /// As told by [`Provider::quiet`].
    checking: bool,
    /// Replaced by tests.
    pub(super) disk_of: fn(&VolumeInfo) -> Option<u32>,
}

impl<S: ChangeStream> Composite<S> {
    pub fn with_stream(info: VolumeInfo, exclusions: Exclusions, stream: S) -> Self {
        Composite { info, exclusions, stream, checking: false, disk_of: disk::disk_of }
    }
}

impl<S: ChangeStream> Provider for Composite<S> {
    fn info(&self) -> &VolumeInfo {
        &self.info
    }

    fn quiet(&mut self, checking_only: bool) {
        self.checking = checking_only;
    }

    /// One full walk and one check at a time per physical disk, and a full walk does not wait for a
    /// check (see `disk`). The wait for the disk ends with `cancel`.
    fn scan(
        &mut self,
        sink: &mut dyn EntrySink,
        progress: &dyn Fn(u64),
        cancel: &CancelToken,
    ) -> io::Result<ScanOutcome> {
        crate::ntfs::refuse_raised()?;
        let _permit = match (self.disk_of)(&self.info) {
            Some(disk) => match DISKS.acquire(disk, self.checking, cancel) {
                Some(permit) => Some(permit),
                None => return Ok(ScanOutcome { cursor: None, complete: false, skipped: 0 }),
            },
            None => None,
        };
        // Only now: a stream that must be drained would overflow during the wait.
        let cursor = self.stream.head()?;
        let options =
            WalkOptions { exclusions: &self.exclusions, background: self.checking, ..Default::default() };
        let stream = &mut self.stream;
        let outcome =
            walk::run(&self.info, &options, Method::default(), sink, progress, cancel, &mut || {
                stream.pump()
            })?;
        Ok(ScanOutcome { cursor, ..outcome })
    }

    fn poll(
        &mut self,
        cursor: &mut Cursor,
        out: &mut Vec<Change>,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> io::Result<PollOutcome> {
        crate::ntfs::refuse_raised()?;
        self.stream.poll(cursor, out, timeout, cancel)
    }

    /// Does not wait for the disk: it is for a change that is happening, or that the user asked for.
    fn scan_folder(
        &mut self,
        path: &[u16],
        id: FileId,
        sink: &mut dyn EntrySink,
        cancel: &CancelToken,
    ) -> io::Result<()> {
        let options = WalkOptions { exclusions: &self.exclusions, ..Default::default() };
        match walk::walk_folder(&self.info, path, id, &options, sink, cancel)?.complete {
            true => Ok(()),
            false => Err(io::ErrorKind::Interrupted.into()),
        }
    }
}

/// Walk plus `ReadDirectoryChangesW`: non-NTFS volumes, shares and custom folders.
pub type WalkProvider = Composite<Watcher>;

impl WalkProvider {
    pub fn new(info: VolumeInfo, exclusions: Exclusions) -> Self {
        let watcher = Watcher::new(info.clone(), &exclusions);
        Composite::with_stream(info, exclusions, watcher)
    }
}
