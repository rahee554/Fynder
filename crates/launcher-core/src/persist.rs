//! File rules shared by settings and history: size limited reads, corrupt files moved aside instead
//! of being overwritten, and atomic replacement. Portable std only. Owner: SF-12.

use serde::Serialize;
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// What `load` found. Defaults are in use whenever the note is not `Loaded`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadNote {
    /// No file yet.
    Missing,
    /// Read and valid. `from_version` is the stored version (0 when absent). `migrated` is true when
    /// the content was upgraded in memory; the next save writes the current version.
    Loaded { from_version: u32, migrated: bool },
    /// Not usable. The file was moved to `moved_to`; `None` when moving failed, and then the file is
    /// still in place and the next save replaces it.
    Corrupt { reason: String, moved_to: Option<PathBuf> },
    /// The file exists but could not be read (for example it is locked). It is left alone.
    Unreadable { reason: String },
}

pub(crate) enum Raw {
    Missing,
    Value(serde_json::Map<String, Value>),
    Invalid(String),
    Unreadable(String),
}

/// Reads a JSON object from `path`, refusing files larger than `max_bytes`.
pub(crate) fn read_object(path: &Path, max_bytes: u64) -> Raw {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Raw::Missing,
        Err(e) => return Raw::Unreadable(e.to_string()),
    };
    let mut buf = Vec::new();
    if let Err(e) = file.take(max_bytes.saturating_add(1)).read_to_end(&mut buf) {
        return Raw::Unreadable(e.to_string());
    }
    if buf.len() as u64 > max_bytes {
        return Raw::Invalid(format!("larger than {max_bytes} bytes"));
    }
    match parse_object(&buf) {
        Ok(map) => Raw::Value(map),
        Err(reason) => Raw::Invalid(reason),
    }
}

/// Parses a UTF-8 BOM (Notepad writes one) followed by a JSON object.
pub(crate) fn parse_object(bytes: &[u8]) -> Result<serde_json::Map<String, Value>, String> {
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err("top level is not a JSON object".to_string()),
        Err(e) => Err(format!("invalid JSON: {e}")),
    }
}

/// Moves an unusable file aside as `<stem>.corrupt-<n>.json`, never over an existing file.
pub(crate) fn quarantine(path: &Path) -> Option<PathBuf> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let dir = path.parent()?;
    for n in 1..=9_999u32 {
        let candidate = dir.join(format!("{stem}.corrupt-{n}.json"));
        if !candidate.exists() {
            return fs::rename(path, &candidate).ok().map(|_| candidate);
        }
    }
    None
}

/// The files that [`quarantine`] made for `path`.
pub(crate) fn quarantined(path: &Path) -> io::Result<Vec<PathBuf>> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    siblings(path, &format!("{stem}.corrupt-"), ".json")
}

/// Temporary files for `path` that [`write_atomic`] left behind because the program was killed.
/// Nobody may be writing `path` at the same time.
pub(crate) fn abandoned(path: &Path) -> io::Result<Vec<PathBuf>> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    siblings(path, &format!(".{name}."), ".tmp")
}

/// Files next to `path` that are called `prefix`, digits and dots, `suffix`.
fn siblings(path: &Path, prefix: &str, suffix: &str) -> io::Result<Vec<PathBuf>> {
    let Some(dir) = path.parent() else { return Ok(Vec::new()) };
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let ours = |name: &str| {
        let number = name.strip_prefix(prefix).and_then(|n| n.strip_suffix(suffix));
        number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
    };
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if ours(&entry.file_name().to_string_lossy()) {
            found.push(entry.path());
        }
    }
    Ok(found)
}

/// A corrupt file: move it aside and describe what happened.
pub(crate) fn corrupt(path: &Path, reason: String) -> LoadNote {
    LoadNote::Corrupt { reason, moved_to: quarantine(path) }
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Writes `bytes` to a new temporary file in the same folder, flushes it, then renames it over
/// `path`. A failure leaves the previous file intact and removes the temporary file.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{}.{}.{seq}.tmp", name.to_string_lossy(), std::process::id()));
    let result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Pretty JSON with a trailing newline, written atomically.
pub(crate) fn save_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    /// A fresh folder under the system temp directory, removed on drop.
    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn new(tag: &str) -> TempDir {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("launcher-core-{tag}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            TempDir(dir)
        }

        pub(crate) fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }

        pub(crate) fn dir(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::TempDir;
    use super::*;

    #[test]
    fn atomic_write_replaces_existing_file_and_leaves_no_temp_files() {
        let dir = TempDir::new("atomic");
        let path = dir.file("settings.json");
        fs::write(&path, b"old").unwrap();
        write_atomic(&path, b"new content").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new content");
        let names: Vec<String> = fs::read_dir(dir.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json".to_string()]);
    }

    #[test]
    fn quarantine_numbers_each_corrupt_file_and_keeps_contents() {
        let dir = TempDir::new("quarantine");
        let path = dir.file("settings.json");
        fs::write(&path, b"{ broken").unwrap();
        let first = quarantine(&path).expect("first move");
        assert_eq!(first.file_name().unwrap(), "settings.corrupt-1.json");
        fs::write(&path, b"[]").unwrap();
        let second = quarantine(&path).expect("second move");
        assert_eq!(second.file_name().unwrap(), "settings.corrupt-2.json");
        assert_eq!(fs::read(&first).unwrap(), b"{ broken");
        assert!(!path.exists());
    }

    #[test]
    fn read_object_handles_bom_size_and_shape() {
        let dir = TempDir::new("read");
        let path = dir.file("a.json");
        assert!(matches!(read_object(&path, 100), Raw::Missing));
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"version":1}"#);
        fs::write(&path, &bytes).unwrap();
        assert!(matches!(read_object(&path, 100), Raw::Value(_)));
        assert!(matches!(read_object(&path, 4), Raw::Invalid(_)));
        fs::write(&path, b"[1,2]").unwrap();
        assert!(matches!(read_object(&path, 100), Raw::Invalid(_)));
        fs::write(&path, b"\"text\"").unwrap();
        assert!(matches!(read_object(&path, 100), Raw::Invalid(_)));
    }

    #[test]
    fn write_atomic_into_missing_folder_creates_it() {
        let dir = TempDir::new("mkdir");
        let path = dir.file("nested/deeper/x.json");
        write_atomic(&path, b"{}").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{}");
    }
}
