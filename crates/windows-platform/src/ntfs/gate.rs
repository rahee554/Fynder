//! Keeps names that this user may not list out of the index.
//!
//! The MFT names everything on the volume, so the helper's stream does too, and those names pass
//! through the memory of this unelevated process. The gate marks every folder that this process can
//! not list as [`flags::UNLISTED`]; the engine's builder then drops all that is below it, so that
//! such names are never stored, searched or shown.
use super::mft::RecordSink;
use super::{handle, own, win};
use index_engine::provider::{EntrySink, FileId, RawEntry};
use search_core::{flags, CancelToken};
use std::fs::{File, OpenOptions};
use std::io;
use std::ops::Range;
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Storage::FileSystem::{
    FileIdType, OpenFileById, FILE_FLAGS_AND_ATTRIBUTES, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0,
    FILE_SHARE_MODE,
};

const FILE_LIST_DIRECTORY: u32 = 0x1;
const SYNCHRONIZE: u32 = 0x10_0000;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const SHARE_ALL: u32 = 7;

/// Opens wait for the disk far more than for the CPU.
const THREADS: usize = 8;
/// Folders with one security id that must refuse before the id counts as closed. A single refusal
/// can have another cause, such as a folder that is being deleted or opened exclusively.
const REFUSALS: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Listing {
    Allowed,
    Refused,
    /// Deleted since the scan read it: says nothing about other folders.
    Gone,
}

/// Opens the root of a drive for listing. Fails when the user may not list it, and then nothing on
/// the volume may be shown.
pub(super) fn open_root(volume: char) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | SYNCHRONIZE)
        .share_mode(SHARE_ALL)
        .custom_flags(BACKUP_SEMANTICS)
        .open(format!(r"{volume}:\"))
}

/// Whether this process can list folder `id` on the volume of `root`.
pub(super) fn listing(root: &File, id: FileId) -> Listing {
    let descriptor = FILE_ID_DESCRIPTOR {
        dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id as i64 },
    };
    // SAFETY: the descriptor is initialised and `root` is open.
    let opened = unsafe {
        OpenFileById(
            handle(root),
            &descriptor,
            FILE_LIST_DIRECTORY | SYNCHRONIZE,
            FILE_SHARE_MODE(SHARE_ALL),
            None,
            FILE_FLAGS_AND_ATTRIBUTES(BACKUP_SEMANTICS | OPEN_REPARSE_POINT),
        )
    };
    match opened.map(own).map_err(win) {
        Ok(_) => Listing::Allowed,
        // not found, a stale id ("invalid parameter"), delete pending
        Err(e) if matches!(e.raw_os_error(), Some(2 | 3 | 87 | 303)) => Listing::Gone,
        Err(_) => Listing::Refused,
    }
}

struct Folder {
    id: FileId,
    parent: FileId,
    modified: Option<i64>,
    /// End of the name in `Gate::names`.
    name_end: usize,
    security: u32,
    flags: u8,
}

/// Passes files on at once and holds folders back until the stream has ended. The checks then
/// neither stall the pipe nor make the disk seek while the helper reads the MFT.
pub(super) struct Gate<'a> {
    sink: &'a mut dyn EntrySink,
    folders: Vec<Folder>,
    names: Vec<u16>,
}

impl RecordSink for Gate<'_> {
    fn push(&mut self, e: RawEntry<'_>, security: u32) {
        if e.flags & flags::DIR == 0 {
            return self.sink.push(e);
        }
        self.names.extend_from_slice(e.name);
        self.folders.push(Folder {
            id: e.id,
            parent: e.parent,
            modified: e.modified,
            name_end: self.names.len(),
            security,
            flags: e.flags,
        });
    }
}

impl<'a> Gate<'a> {
    pub fn new(sink: &'a mut dyn EntrySink) -> Self {
        Gate { sink, folders: Vec::new(), names: Vec::new() }
    }

    /// Checks and passes on the folders. Returns how many can not be listed, or `None` when
    /// cancelled. Folders with the same security id had the same security descriptor when the MFT was
    /// read, and this process has one token, so three folders that open speak for all of them. If one
    /// opens and one does not, the rights have changed since and each folder is checked. Id 0 means
    /// unknown: those folders are checked one by one.
    pub fn finish(self, check: &(impl Fn(FileId) -> Listing + Sync), cancel: &CancelToken) -> Option<u64> {
        let Gate { sink, folders, names } = self;
        let mut order: Vec<usize> = (0..folders.len()).collect();
        order.sort_by_key(|&i| folders[i].security);
        let mut groups: Vec<Range<usize>> = Vec::new();
        for (at, &i) in order.iter().enumerate() {
            let security = folders[i].security;
            match groups.last_mut() {
                Some(g) if security != 0 && folders[order[g.start]].security == security => g.end = at + 1,
                _ => groups.push(at..at + 1),
            }
        }

        // The folders of one group that can be listed.
        let listable = |group: &Range<usize>| -> Vec<usize> {
            let members = &order[group.clone()];
            // Neighbours are often changed together, so ask the last and the middle one early.
            let mut sample = members.to_vec();
            if sample.len() > 3 {
                let last = sample.len() - 1;
                sample.swap(1, last);
                sample.swap(2, last / 2);
            }
            let (mut allowed, mut refused) = (0, 0);
            for i in sample {
                if cancel.is_cancelled() {
                    return Vec::new();
                }
                match check(folders[i].id) {
                    Listing::Allowed => allowed += 1,
                    Listing::Refused => refused += 1,
                    Listing::Gone => {}
                }
                if allowed > 0 && refused > 0 {
                    let open =
                        |&&i: &&usize| !cancel.is_cancelled() && check(folders[i].id) == Listing::Allowed;
                    return members.iter().filter(open).copied().collect();
                }
                if allowed == 3 || refused == REFUSALS {
                    break;
                }
            }
            if allowed > 0 {
                members.to_vec()
            } else {
                Vec::new()
            }
        };
        let next = AtomicUsize::new(0);
        let work = || {
            let mut open = Vec::new();
            while let Some(group) = groups.get(next.fetch_add(1, Ordering::Relaxed)) {
                open.extend(listable(group));
            }
            open
        };
        // Closed unless a check said otherwise.
        let mut closed = vec![true; folders.len()];
        std::thread::scope(|s| {
            let workers: Vec<_> = (0..THREADS.min(groups.len())).map(|_| s.spawn(work)).collect();
            for open in workers.into_iter().filter_map(|w| w.join().ok()) {
                open.into_iter().for_each(|i| closed[i] = false);
            }
        });
        if cancel.is_cancelled() {
            return None;
        }

        let mut start = 0;
        for (f, &closed) in folders.iter().zip(&closed) {
            let name = &names[start..f.name_end];
            start = f.name_end;
            let mark = if closed { flags::UNLISTED } else { 0 };
            sink.push(RawEntry {
                id: f.id,
                parent: f.parent,
                name,
                size: None,
                modified: f.modified,
                flags: f.flags | mark,
            });
        }
        Some(closed.iter().filter(|&&c| c).count() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::super::journal::dir_id;
    use super::super::testutil::set_dacl;
    use super::*;
    use search_core::cancel::CancelSource;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use windows::core::HSTRING;

    /// Id to flags.
    #[derive(Default)]
    struct Seen(HashMap<u64, u8>);
    impl EntrySink for Seen {
        fn push(&mut self, e: RawEntry<'_>) {
            assert_eq!(e.name, [e.id as u16; 3], "names stay with their folders");
            assert!(self.0.insert(e.id, e.flags).is_none());
        }
    }

    fn run(
        folders: &[(u64, u32)],
        check: impl Fn(u64) -> Listing + Sync,
        cancel: &CancelToken,
    ) -> (Option<u64>, HashMap<u64, u8>) {
        let mut seen = Seen::default();
        let mut gate = Gate::new(&mut seen);
        for &(id, security) in folders {
            let name = [id as u16; 3];
            let e = RawEntry { id, parent: 5, name: &name, size: None, modified: None, flags: flags::DIR };
            gate.push(e, security);
        }
        let closed = gate.finish(&check, cancel);
        (closed, seen.0)
    }

    const CLOSED: u8 = flags::DIR | flags::UNLISTED;

    #[test]
    fn one_answer_per_security_id_and_every_folder_without_one() {
        let asked = Mutex::new(Vec::new());
        let check = |id: u64| {
            asked.lock().unwrap().push(id);
            match id {
                20 | 30 | 31 | 41 => Listing::Refused,
                50 | 60 => Listing::Gone,
                _ => Listing::Allowed,
            }
        };
        let folders = [
            (10, 7), // open
            (20, 8), // closed
            (11, 7),
            (12, 7),
            (13, 7),
            (30, 9), // closed twice
            (31, 9),
            (40, 0), // unknown ids, each on its own
            (41, 0),
            (50, 3), // deleted, but another folder with the id is there
            (51, 3),
            (60, 4), // deleted
        ];
        let (closed, seen) = run(&folders, check, &CancelToken::never());
        assert_eq!(closed, Some(5));
        for (id, _) in folders {
            let want = if [20, 30, 31, 41, 60].contains(&id) { CLOSED } else { flags::DIR };
            assert_eq!(seen[&id], want, "{id}");
        }
        assert!(
            !asked.into_inner().unwrap().contains(&11),
            "the first, the last and the middle one answered"
        );
    }

    #[test]
    fn one_folder_that_opens_does_not_clear_its_group() {
        let many: Vec<(u64, u32)> = (100..120).map(|id| (id, 1)).collect();
        // The first was opened by an administrator after the MFT was read; and one further down.
        for opened in [[100, 100], [103, 117]] {
            let check = |id| if opened.contains(&id) { Listing::Allowed } else { Listing::Refused };
            let (closed, seen) = run(&many, check, &CancelToken::never());
            for (id, _) in &many {
                assert_eq!(seen[id] == flags::DIR, opened.contains(id), "{id}");
            }
            assert_eq!(closed, Some(20 - if opened[0] == opened[1] { 1 } else { 2 }));
        }
    }

    #[test]
    fn refusals_are_bounded_and_deletions_are_not() {
        let many: Vec<(u64, u32)> = (100..1100).map(|id| (id, 1)).collect();
        let asked = AtomicUsize::new(0);
        let refuse = |_| {
            asked.fetch_add(1, Ordering::Relaxed);
            Listing::Refused
        };
        assert_eq!(run(&many, refuse, &CancelToken::never()).0, Some(1000));
        assert_eq!(asked.into_inner(), REFUSALS as usize);
        let last = |id| if id == 1099 { Listing::Allowed } else { Listing::Gone };
        assert_eq!(run(&many, last, &CancelToken::never()).0, Some(0));
    }

    #[test]
    fn files_pass_at_once_and_a_cancelled_check_passes_no_folder() {
        let mut seen = Seen::default();
        let mut gate = Gate::new(&mut seen);
        let e = RawEntry { id: 1, parent: 5, name: &[1; 3], size: Some(1), modified: None, flags: 0 };
        gate.push(e, 0);
        drop(gate);
        assert_eq!(seen.0.len(), 1);

        let source = CancelSource::default();
        let old = source.next();
        source.next();
        let (closed, seen) = run(&[(10, 1)], |_| Listing::Allowed, &old);
        assert_eq!((closed, seen.len()), (None, 0));
    }

    /// A folder below the temp folder in which `closed` can not be listed by anyone until dropped.
    struct Closed(PathBuf);
    impl Closed {
        fn new() -> Closed {
            let top = std::env::temp_dir().join(format!("fynder-gate-{}", std::process::id()));
            std::fs::create_dir_all(top.join(r"closed\nested")).unwrap();
            std::fs::create_dir_all(top.join("open")).unwrap();
            Closed(top)
        }
        fn close(&self) {
            // everyone: not FILE_LIST_DIRECTORY, but all else
            set_dacl(&self.0.join("closed"), "D:P(D;;0x1;;;WD)(A;;FA;;;WD)");
        }
    }
    impl Drop for Closed {
        fn drop(&mut self) {
            set_dacl(&self.0.join("closed"), "D:P(A;;FA;;;WD)");
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn real_folders_are_checked_by_id() {
        let t = Closed::new();
        let id = |name: &str| {
            let path: Vec<u16> = HSTRING::from(t.0.join(name).as_os_str()).iter().copied().collect();
            dir_id(&path).unwrap()
        };
        let (open, closed, nested) = (id("open"), id("closed"), id(r"closed\nested"));
        let drive = t.0.to_string_lossy().chars().next().unwrap();
        let root = open_root(drive).unwrap();
        assert_eq!(listing(&root, closed), Listing::Allowed);
        t.close();
        assert!(std::fs::read_dir(t.0.join("closed")).is_err(), "the test folder is closed");
        assert_eq!(listing(&root, open), Listing::Allowed);
        assert_eq!(listing(&root, closed), Listing::Refused);
        // Can be listed itself; it is the builder that drops it, being below a closed folder.
        assert_eq!(listing(&root, nested), Listing::Allowed);
        std::fs::remove_dir(t.0.join("open")).unwrap();
        assert_eq!(listing(&root, open), Listing::Gone);
    }
}
