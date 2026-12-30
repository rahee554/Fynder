//! Removes many items, to the Recycle Bin or for good, and says of each one what became of it. One that
//! can not go never keeps the others from going.
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO,
};
use windows::Win32::UI::Shell::{
    FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
};

use super::actions::{check_path, file_operation, has_recycle_bin, perform, shell_item, ActionError, Target};
use super::sink::recycle_only;
use super::{content, ComGuard};

/// Windows takes this many at a time: enough to be quick, few enough to show how far it is.
const AT_ONCE: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    RecycleBin,
    /// There is no way back.
    Forever,
    /// The same, but only what has nothing in it at that very moment.
    ForeverIfEmpty,
}

/// Why an item is still there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Why {
    /// Its drive has no Recycle Bin, or the item is too large for it.
    NoBin,
    InUse,
    NotAllowed,
    NotEmpty,
    /// A file is where a folder was, or the other way round.
    Changed,
    Other,
}

/// `step` hears how many are done and says whether to go on. The answer has one entry for each item that was
/// tried; it is shorter than `items` when it was stopped. What was gone already counts as removed.
///
/// Windows shows nothing, except its own warning before it deletes something that the Recycle Bin can not
/// take. Asking the user is the caller's part.
pub fn remove(
    items: &[Target],
    how: How,
    owner: isize,
    mut step: impl FnMut(usize) -> bool,
) -> Vec<Result<(), Why>> {
    let _com = ComGuard::new();
    let mut out = Vec::with_capacity(items.len());
    if how != How::RecycleBin {
        for item in items {
            out.push(check(item).and_then(|there| match there {
                true => forever(&item.path, how == How::ForeverIfEmpty).or_else(reason),
                false => Ok(()),
            }));
            if !step(out.len()) {
                break;
            }
        }
        return out;
    }
    let mut bins: HashMap<PathBuf, bool> = HashMap::new();
    for some in items.chunks(AT_ONCE) {
        let mut results: Vec<Result<bool, Why>> = some.iter().map(check).collect();
        for (item, result) in some.iter().zip(&mut results) {
            let root = item.path.ancestors().last().unwrap_or(&item.path);
            let mut bin = || *bins.entry(root.into()).or_insert_with(|| has_recycle_bin(root));
            if *result == Ok(true) && !bin() {
                *result = Err(Why::NoBin);
            }
        }
        let go: Vec<&Path> = some
            .iter()
            .zip(&results)
            .filter(|(_, r)| **r == Ok(true))
            .map(|(i, _)| i.path.as_path())
            .collect();
        let refused = !go.is_empty() && recycle(&go, owner);
        for (item, result) in some.iter().zip(results) {
            out.push(match result {
                Ok(true) if is_there(&item.path) => {
                    // One that fails can end the work on those after it: this one alone, then.
                    let refused = if go.len() > 1 { recycle(&[&item.path], owner) } else { refused };
                    match is_there(&item.path) {
                        true if refused => Err(Why::NoBin),
                        true => Err(why_not(&item.path)),
                        false => Ok(()),
                    }
                }
                Ok(_) => Ok(()),
                Err(why) => Err(why),
            });
        }
        if !step(out.len()) {
            break;
        }
    }
    out
}

fn is_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).map_or_else(|e| !is_gone(&e), |_| true)
}

fn is_gone(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

/// Whether the item is there, and still what was shown.
fn check(item: &Target) -> Result<bool, Why> {
    // A whole drive has no parent.
    if check_path(&item.path).is_err() || item.path.parent().is_none() {
        return Err(Why::NotAllowed);
    }
    match std::fs::symlink_metadata(&item.path) {
        Ok(meta) => {
            let is_dir = meta.file_attributes() & 0x10 != 0;
            if item.is_dir.is_some_and(|shown| shown != is_dir) {
                return Err(Why::Changed);
            }
            Ok(true)
        }
        Err(e) if is_gone(&e) => Ok(false),
        Err(e) => reason(e).map(|()| false),
    }
}

/// `Ok` if the item is gone, which is what was wanted.
fn reason(e: io::Error) -> Result<(), Why> {
    Err(match e.raw_os_error() {
        _ if is_gone(&e) => return Ok(()),
        // access denied, write protected
        Some(5 | 19) => Why::NotAllowed,
        // sharing and lock violation, the folder is somebody's current one
        Some(16 | 32 | 33) => Why::InUse,
        Some(145) => Why::NotEmpty,
        _ => Why::Other,
    })
}

/// True if Windows wanted to delete something for good, which was stopped.
fn recycle(paths: &[&Path], owner: isize) -> bool {
    let refused = Arc::new(AtomicBool::new(false));
    let sink = recycle_only(refused.clone());
    let run = || -> Result<(), ActionError> {
        let op = file_operation(owner)?;
        // SAFETY: COM calls on live objects; the sink outlives PerformOperations.
        unsafe {
            op.SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOFX_RECYCLEONDELETE
                    | FOF_WANTNUKEWARNING
                    | FOF_NOCONFIRMATION
                    | FOF_NOERRORUI
                    | FOF_SILENT,
            )?;
            for p in paths {
                // One that went meanwhile must not stop the others.
                if let Ok(item) = shell_item(p) {
                    op.DeleteItem(&item, &sink)?;
                }
            }
        }
        perform(&op)
    };
    // What became of each item is looked at on the disk.
    let _ = run();
    refused.load(Ordering::Relaxed)
}

/// The right to delete, and to see what it is.
const DELETE: u32 = 0x1_0000 | 0x80;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// Others may read it or delete it, but not have it open for writing.
const SHARE_READ_DELETE: u32 = 1 | 4;

/// Asks for the right to delete, without using it.
fn why_not(path: &Path) -> Why {
    let opened =
        OpenOptions::new().access_mode(DELETE).custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT).open(path);
    opened.err().and_then(|e| reason(e).err()).unwrap_or(Why::Other)
}

fn forever(path: &Path, only_empty: bool) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    let is_dir = meta.file_attributes() & 0x10 != 0;
    match (is_dir, only_empty) {
        // Refuses a folder with something in it.
        (true, true) if content::is_empty_folder(path) => std::fs::remove_dir(path),
        (true, true) => Err(io::Error::from_raw_os_error(145)),
        (false, true) => empty_file(path),
        // A link to a folder: the link goes, not what it leads to.
        (true, false) if meta.file_attributes() & 0x400 != 0 => std::fs::remove_dir(path),
        (true, false) => std::fs::remove_dir_all(path),
        (false, false) => std::fs::remove_file(path),
    }
}

/// While it is open here nobody can write into it, so it is still empty when it goes.
fn empty_file(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(SHARE_READ_DELETE)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if meta.len() != 0 || !content::is_empty_file(path) {
        return Err(io::Error::from_raw_os_error(145));
    }
    let info = FILE_DISPOSITION_INFO { DeleteFile: true.into() };
    // SAFETY: an open file and a structure of the size that is given.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const info).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
}

#[cfg(test)]
mod tests {
    use super::super::testutil::TempDir;
    use super::*;

    fn file(path: &Path, text: &str) -> Target {
        std::fs::write(path, text).expect("write");
        Target::new(path, false)
    }

    fn junction(at: &Path, to: &Path) {
        let done = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .args([at, to])
            .output()
            .expect("cmd");
        assert!(done.status.success(), "{done:?}");
    }

    #[test]
    fn one_that_can_not_go_does_not_stop_the_others() {
        let dir = TempDir::new("remove");
        let at = |name: &str| dir.path().join(name);
        let items = [
            file(&at("a.txt"), "x"),
            file(&at("open.txt"), "x"),
            Target::new(at("gone.txt"), false),
            Target::new(file(&at("now a file"), "").path, true),
            file(&at("b.txt"), "x"),
        ];
        let open = OpenOptions::new().read(true).share_mode(0).open(at("open.txt")).expect("open");
        let mut steps = Vec::new();
        let done = remove(&items, How::Forever, 0, |n| {
            steps.push(n);
            true
        });
        assert_eq!(done, [Ok(()), Err(Why::InUse), Ok(()), Err(Why::Changed), Ok(())]);
        assert_eq!(steps, [1, 2, 3, 4, 5]);
        assert!(!at("a.txt").exists() && at("open.txt").exists() && !at("b.txt").exists());
        assert_eq!(why_not(&at("open.txt")), Why::InUse);
        drop(open);
        assert_eq!(remove(&items[1..2], How::Forever, 0, |_| true), [Ok(())]);
    }

    #[test]
    fn it_can_be_stopped() {
        let dir = TempDir::new("remove-stop");
        let items: Vec<Target> = (0..5).map(|i| file(&dir.path().join(format!("{i}.txt")), "")).collect();
        assert_eq!(remove(&items, How::ForeverIfEmpty, 0, |n| n < 2).len(), 2);
        assert_eq!(items.iter().filter(|i| i.path.exists()).count(), 3);
    }

    #[test]
    fn what_has_something_in_it_is_not_empty() {
        let dir = TempDir::new("remove-empty");
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir_all(at("full").join("inner")).expect("dirs");
        std::fs::create_dir(at("nothing")).expect("dir");
        let items = [
            file(&at("empty.txt"), ""),
            file(&at("text.txt"), "x"),
            Target::new(at("full"), true),
            Target::new(at("nothing"), true),
        ];
        let done = remove(&items, How::ForeverIfEmpty, 0, |_| true);
        assert_eq!(done, [Ok(()), Err(Why::NotEmpty), Err(Why::NotEmpty), Ok(())]);
        assert!(at("text.txt").exists() && at("full").join("inner").exists());
        // Somebody is about to write into it.
        let item = file(&at("log.txt"), "");
        let _writer = OpenOptions::new().append(true).open(at("log.txt")).expect("open");
        assert_eq!(remove(&[item], How::ForeverIfEmpty, 0, |_| true), [Err(Why::InUse)]);
        assert_eq!(remove(&items[2..3], How::Forever, 0, |_| true), [Ok(())]);
        assert!(!at("full").exists());
    }

    #[test]
    fn what_a_link_leads_to_stays() {
        let dir = TempDir::new("remove-link");
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir_all(at("kept")).expect("dir");
        std::fs::create_dir_all(at("folder")).expect("dir");
        file(&at("kept").join("file.txt"), "x");
        junction(&at("link"), &at("kept"));
        junction(&at("folder").join("link"), &at("kept"));
        let items = [Target::new(at("link"), true), Target::new(at("folder"), true)];
        assert_eq!(remove(&items[..1], How::ForeverIfEmpty, 0, |_| true), [Err(Why::NotEmpty)]);
        assert_eq!(remove(&items, How::Forever, 0, |_| true), [Ok(()), Ok(())]);
        assert!(!at("link").exists() && !at("folder").exists());
        assert!(at("kept").join("file.txt").exists());
    }

    #[test]
    fn drives_and_odd_paths_are_refused() {
        for path in [r"E:\", r"\\.\C:", "file.txt", r"C:\a\..\b"] {
            assert_eq!(check(&Target::from(PathBuf::from(path))), Err(Why::NotAllowed), "{path}");
        }
    }

    /// Four items of the test are in the Recycle Bin afterwards.
    #[test]
    #[ignore = "changes the Recycle Bin"]
    fn many_go_to_the_recycle_bin() {
        let dir = TempDir::new("remove-bin");
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir(at("fynder test folder")).expect("dir");
        let items = [
            file(&at("fynder test 1.txt"), ""),
            file(&at("open.txt"), "x"),
            file(&at("fynder test 2.txt"), "text"),
            Target::new(at("fynder test folder"), true),
            Target::new(at("gone"), true),
            file(&at("fynder test 3.txt"), ""),
        ];
        let open = OpenOptions::new().read(true).share_mode(0).open(at("open.txt")).expect("open");
        let done = remove(&items, How::RecycleBin, 0, |_| true);
        assert_eq!(done, [Ok(()), Err(Why::InUse), Ok(()), Ok(()), Ok(()), Ok(())]);
        assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 1);
        drop(open);
    }
}
