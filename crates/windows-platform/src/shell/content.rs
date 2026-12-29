//! Looks whether files hold the same. Nothing is written, and nothing is fetched from the cloud: a file
//! that is only there as a placeholder is refused.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};

use crate::update::sha256;

/// FILE_FLAG_OPEN_NO_RECALL.
const NO_RECALL: u32 = 0x0010_0000;
/// FILE_FLAG_SEQUENTIAL_SCAN.
const SEQUENTIAL: u32 = 0x0800_0000;
/// OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS.
const NOT_HERE: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;
/// What is compared first, at the start and at the end.
const END: u64 = 64 * 1024;

/// Tells one state of one file from any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub size: u64,
    written: u64,
    /// Volume and number of the file. Two paths with the same one are one file.
    pub file: (u32, u64),
}

/// A file that is open for reading.
pub struct Content {
    file: File,
    pub stamp: Stamp,
}

impl Content {
    pub fn open(path: &Path) -> io::Result<Content> {
        let file = OpenOptions::new().read(true).custom_flags(NO_RECALL | SEQUENTIAL).open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.file_attributes() & NOT_HERE != 0 {
            return Err(io::Error::other("not a file on this PC"));
        }
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: an open file and a local out parameter.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(io::Error::other)?;
        let number = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
        let stamp = Stamp {
            size: meta.len(),
            written: meta.last_write_time(),
            file: (info.dwVolumeSerialNumber, number),
        };
        Ok(Content { file, stamp })
    }

    /// Whether [`Content::ends`] reads all of it.
    pub fn is_short(&self) -> bool {
        self.stamp.size <= 2 * END
    }

    /// SHA-256 of the first and the last part: files that differ there need no more reading.
    pub fn ends(&mut self) -> io::Result<String> {
        self.file.seek(SeekFrom::Start(0))?;
        if self.is_short() {
            return sha256(&mut self.file);
        }
        let mut both = Vec::with_capacity(2 * END as usize);
        (&mut self.file).take(END).read_to_end(&mut both)?;
        self.file.seek(SeekFrom::End(-(END as i64)))?;
        (&mut self.file).take(END).read_to_end(&mut both)?;
        sha256(&both[..])
    }

    /// SHA-256 of all of it. `step` hears how many bytes were read and says whether to go on.
    pub fn whole(&mut self, step: impl FnMut(u64) -> bool) -> io::Result<String> {
        self.file.seek(SeekFrom::Start(0))?;
        sha256(Steps { from: &mut self.file, step })
    }
}

struct Steps<'a, F> {
    from: &'a mut File,
    step: F,
}

impl<F: FnMut(u64) -> bool> Read for Steps<'_, F> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let read = self.from.read(to)?;
        if !(self.step)(read as u64) {
            return Err(io::Error::other("stopped"));
        }
        Ok(read)
    }
}

/// The state of a file now, `None` if it is gone or not on this PC.
pub fn stamp(path: &Path) -> Option<Stamp> {
    Content::open(path).ok().map(|c| c.stamp)
}

/// An ordinary folder with nothing in it, not even something hidden.
pub fn is_empty_folder(path: &Path) -> bool {
    let plain = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0);
    plain && std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

/// An ordinary file of 0 bytes. A link has that size too, and so has what stands for an app of the Store.
pub fn is_empty_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_file() && m.len() == 0 && m.file_attributes() & (0x400 | NOT_HERE) == 0)
}

#[cfg(test)]
mod tests {
    use super::super::testutil::TempDir;
    use super::*;

    #[test]
    fn content_is_told_apart() {
        let dir = TempDir::new("content");
        let at = |name: &str| dir.path().join(name);
        let mut large = vec![7u8; 300_000];
        std::fs::write(at("a"), &large).expect("write");
        std::fs::write(at("b"), &large).expect("write");
        large[150_000] = 8;
        std::fs::write(at("middle"), &large).expect("write");
        std::fs::write(at("short"), "x").expect("write");
        std::fs::hard_link(at("a"), at("link")).expect("link");
        let open = |name: &str| Content::open(&at(name)).expect("open");
        let (mut a, mut b, mut middle) = (open("a"), open("b"), open("middle"));
        assert!(!a.is_short() && open("short").is_short());
        assert_eq!(a.ends().unwrap(), b.ends().unwrap());
        assert_eq!(a.ends().unwrap(), middle.ends().unwrap(), "only the ends");
        let mut read = 0;
        let whole = a.whole(|n| {
            read += n;
            true
        });
        assert_eq!((whole.unwrap(), read), (b.whole(|_| true).unwrap(), 300_000));
        assert_ne!(a.whole(|_| true).unwrap(), middle.whole(|_| true).unwrap());
        assert!(a.whole(|_| false).is_err(), "it can be stopped");
        assert_eq!(a.stamp.file, open("link").stamp.file, "one file under two names");
        assert_ne!(a.stamp.file, b.stamp.file);
        assert!(stamp(&at("gone")).is_none() && stamp(dir.path()).is_none());
    }

    #[test]
    fn folders_that_hold_nothing() {
        let dir = TempDir::new("empty");
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir_all(at("full").join("inner")).expect("dirs");
        assert!(!is_empty_folder(&at("full")) && is_empty_folder(&at("full").join("inner")));
        std::fs::write(at("file"), "x").expect("write");
        assert!(!is_empty_folder(&at("file")) && !is_empty_folder(&at("gone")));
        std::fs::write(at("nothing"), "").expect("write");
        assert!(is_empty_file(&at("nothing")) && !is_empty_file(&at("file")));
        assert!(!is_empty_file(&at("gone")) && !is_empty_file(&at("full")));
    }
}
