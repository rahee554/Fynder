//! One walk at a time per physical disk.
//!
//! Walks of several volumes on one disk make its head travel between them, and each keeps its
//! collected entries in memory until it is done. [`DISKS`] hands out, per disk number, one permit
//! for a full scan and one for a check. A full scan waits only for another full scan: somebody is
//! waiting for it, and a running check is in background mode and gives way by itself. A check waits
//! for both.
//! A volume whose disk is unknown, and every network volume, takes none: a share has no local head,
//! and a server that does not answer must not hold other shares back.
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use index_engine::provider::VolumeInfo;
use parking_lot::{Condvar, Mutex};
use search_core::CancelToken;
use windows::Win32::System::Ioctl::{IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER};
use windows::Win32::System::IO::DeviceIoControl;

use super::nt;

// Not in the enabled parts of the `windows` crate.
const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
const FILE_DEVICE_DISK: u32 = 7;

/// The disk in a `STORAGE_DEVICE_NUMBER`: type, number, partition. Each type counts from 0 on its
/// own, so the number of a CD-ROM or a mounted image says nothing about a disk.
fn of_a_disk([kind, number, _]: [u32; 3]) -> Option<u32> {
    (kind == FILE_DEVICE_DISK).then_some(number)
}

/// How long a waiting volume sleeps before it looks at its token again.
const LOOK: Duration = Duration::from_millis(50);

/// The number of the physical disk that holds the volume of `info`, the first one for a volume on
/// several disks. Asks with no access rights, which needs no privilege and wakes no sleeping disk.
pub(super) fn disk_of(info: &VolumeInfo) -> Option<u32> {
    if info.network {
        return None;
    }
    let b = info.root.as_bytes();
    if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
        return None;
    }
    let path: Vec<u16> = format!(r"\\.\{}", &info.root[..2]).encode_utf16().chain([0]).collect();
    let volume = nt::open_path(&path, 0, 0).ok()?;
    let ask = |code: u32, out: &mut [u32]| {
        let mut bytes = 0;
        // SAFETY: `out` is writable for the size passed with it; the call is synchronous.
        let result = unsafe {
            DeviceIoControl(
                nt::handle(&volume),
                code,
                None,
                0,
                Some(out.as_mut_ptr().cast()),
                size_of_val(out) as u32,
                Some(&mut bytes),
                None,
            )
        };
        (result, bytes as usize)
    };
    let mut number = [0u32; size_of::<STORAGE_DEVICE_NUMBER>() / 4];
    if ask(IOCTL_STORAGE_GET_DEVICE_NUMBER, &mut number).0.is_ok() {
        return of_a_disk(number);
    }
    // VOLUME_DISK_EXTENTS: the count, padding, then 24 bytes per extent starting with its disk.
    // With more extents than fit, the call fails with "more data" and the first ones are filled in.
    let mut extents = [0u32; 2 + 6 * 8];
    let (result, bytes) = ask(IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &mut extents);
    let filled = result.map_or_else(|e| nt::win_error(e).raw_os_error() == Some(234), |()| bytes >= 12);
    (filled && extents[0] > 0).then_some(extents[2])
}

#[derive(Default)]
struct Line {
    /// A full scan holds its permit.
    full: bool,
    /// A check holds its permit, possibly beside a full scan that came later.
    check: bool,
    next: u64,
    /// `(only checking, ticket)`: full scans go first, then by arrival.
    waiting: BTreeSet<(bool, u64)>,
}

/// Who walks which disk.
#[derive(Default)]
pub(super) struct Disks {
    lines: Mutex<Option<HashMap<u32, Line>>>,
    turn: Condvar,
}

/// All volumes of this process.
pub(super) static DISKS: Disks = Disks { lines: Mutex::new(None), turn: Condvar::new() };

/// The disk is this volume's until dropped, also when the walk panics.
pub(super) struct Permit<'a> {
    disks: &'a Disks,
    disk: u32,
    checking: bool,
}

impl Disks {
    /// Waits for `disk`; `None` when `cancel` fires first.
    pub fn acquire(&self, disk: u32, checking: bool, cancel: &CancelToken) -> Option<Permit<'_>> {
        let mut lines = self.lines.lock();
        let line = lines.get_or_insert_default().entry(disk).or_default();
        let me = (checking, line.next);
        line.next += 1;
        line.waiting.insert(me);
        loop {
            let line = lines.get_or_insert_default().entry(disk).or_default();
            if cancel.is_cancelled() {
                line.waiting.remove(&me);
                self.turn.notify_all();
                return None;
            }
            // Full scans sort first, so a check is at the front only when none of them waits.
            let free = !line.full && !(checking && line.check);
            if free && line.waiting.first() == Some(&me) {
                line.waiting.pop_first();
                *(if checking { &mut line.check } else { &mut line.full }) = true;
                return Some(Permit { disks: self, disk, checking });
            }
            self.turn.wait_for(&mut lines, LOOK);
        }
    }

    #[cfg(test)]
    pub fn busy(&self, disk: u32) -> bool {
        self.lines.lock().as_ref().and_then(|l| l.get(&disk)).is_some_and(|l| l.full || l.check)
    }

    #[cfg(test)]
    pub fn waiting(&self, disk: u32) -> usize {
        self.lines.lock().as_ref().and_then(|l| l.get(&disk)).map_or(0, |l| l.waiting.len())
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        if let Some(line) = self.disks.lines.lock().as_mut().and_then(|l| l.get_mut(&self.disk)) {
            *(if self.checking { &mut line.check } else { &mut line.full }) = false;
        }
        self.disks.turn.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use search_core::cancel::CancelSource;
    use std::time::Instant;

    fn wait_for(disks: &Disks, disk: u32, waiting: usize) {
        let start = Instant::now();
        while disks.waiting(disk) != waiting {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_full_scan_goes_before_a_check_and_equals_go_by_arrival() {
        let disks = Disks::default();
        let never = CancelToken::never();
        let held = disks.acquire(1, false, &never).unwrap();
        let order = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for (n, (name, checking)) in
                [("check 1", true), ("full 1", false), ("check 2", true), ("full 2", false)]
                    .into_iter()
                    .enumerate()
            {
                let (disks, order, never) = (&disks, &order, &never);
                s.spawn(move || {
                    let _permit = disks.acquire(1, checking, never).unwrap();
                    order.lock().push(name);
                });
                wait_for(disks, 1, n + 1);
            }
            assert!(order.lock().is_empty(), "nobody passes the holder");
            drop(held);
        });
        assert_eq!(order.into_inner(), ["full 1", "full 2", "check 1", "check 2"]);
    }

    #[test]
    fn a_full_scan_passes_a_check_and_a_check_waits_for_both() {
        let disks = Disks::default();
        let never = CancelToken::never();
        let check = disks.acquire(1, true, &never).unwrap();
        // Returns at once although the check holds on; a regression would hang here.
        let full = disks.acquire(1, false, &never).unwrap();
        let order = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            let (disks, order, never) = (&disks, &order, &never);
            s.spawn(move || {
                let _permit = disks.acquire(1, true, never).unwrap();
                order.lock().push("check");
            });
            wait_for(disks, 1, 1);
            s.spawn(move || {
                let _permit = disks.acquire(1, false, never).unwrap();
                order.lock().push("full");
                // The first check still runs, and no full scan does once this one ends.
            });
            wait_for(disks, 1, 2);
            assert!(order.lock().is_empty());
            drop(full);
            wait_for(disks, 1, 1);
            // The second full scan passed the running check; the second check did not.
            while order.lock().is_empty() {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(*order.lock(), ["full"]);
            assert!(disks.busy(1));
            drop(check);
        });
        assert_eq!(order.into_inner(), ["full", "check"]);
        assert!(!disks.busy(1));
    }

    #[test]
    fn a_check_also_waits_for_a_full_scan_alone() {
        let disks = Disks::default();
        let held = disks.acquire(1, false, &CancelToken::never()).unwrap();
        let source = CancelSource::default();
        let token = source.next();
        std::thread::scope(|s| {
            let waiter = s.spawn(|| disks.acquire(1, true, &token).is_none());
            wait_for(&disks, 1, 1);
            source.next();
            assert!(waiter.join().unwrap(), "it was still waiting");
        });
        drop(held);
    }

    #[test]
    fn only_a_disk_has_a_disk_number() {
        assert_eq!(of_a_disk([FILE_DEVICE_DISK, 0, 1]), Some(0));
        // CD-ROM and virtual disk, both number 0.
        assert_eq!(of_a_disk([2, 0, u32::MAX]), None);
        assert_eq!(of_a_disk([0x24, 0, 0]), None);
    }

    #[test]
    fn a_cancelled_waiter_leaves_the_line_quickly() {
        let disks = Disks::default();
        let held = disks.acquire(1, false, &CancelToken::never()).unwrap();
        let source = CancelSource::default();
        let token = source.next();
        std::thread::scope(|s| {
            let waiter = s.spawn(|| disks.acquire(1, false, &token).is_none());
            wait_for(&disks, 1, 1);
            let start = Instant::now();
            source.next();
            assert!(waiter.join().unwrap());
            // The wait looks every 50 ms; the rest is room for a busy machine.
            assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
        });
        assert_eq!(disks.waiting(1), 0);
        drop(held);
        assert!(disks.acquire(1, true, &CancelToken::never()).is_some());
    }

    #[test]
    fn network_volumes_and_folders_without_a_letter_take_no_permit() {
        let info = |root: &str, network| VolumeInfo {
            key: 1,
            root: root.into(),
            root_id: 1,
            label: String::new(),
            file_system: String::new(),
            removable: false,
            network,
        };
        assert_eq!(disk_of(&info(r"\\server\share", true)), None);
        assert_eq!(disk_of(&info("C:", true)), None);
        assert_eq!(disk_of(&info(r"\\?\nothing", false)), None);
    }

    /// Read only.
    #[test]
    #[ignore = "prints the disk numbers of this machine's volumes"]
    fn print_disk_numbers() {
        for v in super::super::volumes::list_volumes() {
            println!("{} {} disk {:?}", v.root, v.file_system, disk_of(&v));
        }
    }
}
