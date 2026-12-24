//! What Windows lists as recently used: the shortcuts in the user's "Recent" folder.
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Recent, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT, SLGP_RAWPATH,
};

use super::ComGuard;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recent {
    /// Taken from the shortcut; the target may be gone.
    pub path: String,
    /// Unix seconds.
    pub opened: i64,
}

fn folder() -> Option<PathBuf> {
    // SAFETY: the returned string is freed below.
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_Recent, KF_FLAG_DEFAULT, None) }.ok()?;
    // SAFETY: NUL-terminated string from the shell.
    let text = unsafe { path.to_string() }.ok();
    // SAFETY: allocated by the call above, freed once.
    unsafe { CoTaskMemFree(Some(path.0 as *const _)) };
    text.map(PathBuf::from)
}

/// The path stored in a shortcut. Does not look for the target, so it touches neither its disk nor
/// the network.
fn target(link: &Path) -> Option<String> {
    let mut buffer = [0u16; 1024];
    // SAFETY: COM is initialised by the caller; the buffer is passed with its length.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        shell.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(link), STGM_READ).ok()?;
        shell.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).ok()?;
    }
    let len = buffer.iter().position(|c| *c == 0)?;
    let path = String::from_utf16(&buffer[..len]).ok()?;
    (!path.is_empty()).then_some(path)
}

/// Shortcuts written after `after`, as `(file, seconds)`, newest first.
fn links(folder: &Path, after: i64, limit: usize) -> Vec<(PathBuf, i64)> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut out: Vec<(PathBuf, i64)> = entries
        .flatten()
        .filter(|e| Path::new(&e.file_name()).extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .filter_map(|e| {
            let written = e.metadata().ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some((e.path(), i64::try_from(written.as_secs()).ok()?))
        })
        .filter(|(_, written)| *written > after)
        .collect();
    out.sort_by_key(|(_, written)| std::cmp::Reverse(*written));
    out.truncate(limit);
    out
}

/// Files and folders used after `after` (Unix seconds), newest first, at most `limit`. Reads a few
/// small files, so call it from a worker thread.
pub fn list(after: i64, limit: usize) -> Vec<Recent> {
    let Some(folder) = folder() else { return Vec::new() };
    let new = links(&folder, after, limit);
    if new.is_empty() {
        return Vec::new();
    }
    let _com = ComGuard::new();
    new.into_iter().filter_map(|(link, opened)| Some(Recent { path: target(&link)?, opened })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_shortcuts_first() {
        let dir = std::env::temp_dir().join(format!("fynder-recent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.lnk", "b.LNK", "c.txt"] {
            std::fs::write(dir.join(name), "no shortcut").unwrap();
        }
        let found = links(&dir, 0, 9);
        assert_eq!(found.len(), 2);
        let newest = found[0].1;
        assert!(links(&dir, newest, 9).is_empty());
        assert_eq!(links(&dir, 0, 1).len(), 1);
        let _com = ComGuard::new();
        assert_eq!(target(&found[0].0), None, "damaged shortcuts are skipped");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_the_real_list() {
        // Read-only. Nothing is printed: these are the owner's files.
        for r in list(0, 20) {
            assert!(!r.path.is_empty() && r.opened > 0);
        }
    }
}
