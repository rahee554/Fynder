//! Small, bounded previews. Third party preview handlers are never loaded.
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::UNIX_EPOCH;

use search_core::cancel::CancelToken;
use windows::core::PCWSTR;
use windows::Win32::Foundation::SIZE;
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY};

use super::icons::{take_hbitmap, IconPixels};
use super::{is_remote, reach, wide, ComGuard, Reach};

const MAX_TEXT: usize = 64 * 1024;
const MAX_IMAGE_FILE: u64 = 32 << 20;
const IMAGE_SIDE: i32 = 512;
const IMAGE_TYPES: [&str; 7] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "ico"];
const SCAN_LIMIT: usize = 10_000;
const SHOWN_ENTRIES: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    /// Not valid UTF-8; decoded byte for byte as Latin-1.
    Ansi,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderEntry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub size: Option<u64>,
    /// Unix seconds.
    pub modified: Option<i64>,
    /// Windows file attributes; 0 when not read.
    pub attributes: u32,
    /// The content was left alone because reading it could use the network.
    pub offline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preview {
    Text {
        content: String,
        truncated: bool,
        encoding: Encoding,
    },
    Image(IconPixels),
    /// Folders first. `files` and `dirs` stop counting after 10,000 items.
    Folder {
        entries: Vec<FolderEntry>,
        files: usize,
        dirs: usize,
    },
    Info(Info),
    None,
}

/// Decodes the start of a text file; `None` for binary content. `truncated` allows a character cut
/// in half at the end.
fn decode_text(bytes: &[u8], truncated: bool) -> Option<(String, Encoding)> {
    let utf16 = |data: &[u8], big: bool| {
        let units = data.as_chunks::<2>().0.iter().map(|c| {
            let pair = [c[0], c[1]];
            if big {
                u16::from_be_bytes(pair)
            } else {
                u16::from_le_bytes(pair)
            }
        });
        let mut s: String = char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect();
        if truncated && s.ends_with('\u{FFFD}') {
            s.pop();
        }
        (!s.contains('\0')).then_some((s, if big { Encoding::Utf16Be } else { Encoding::Utf16Le }))
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, false);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, true);
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if bytes.contains(&0) {
        // Mostly-ASCII UTF-16 without a mark: every high byte zero, no low byte zero.
        let le = bytes.len() >= 4
            && bytes.as_chunks::<2>().0.iter().filter(|c| c[1] == 0).count() * 10 >= bytes.len() / 2 * 9
            && bytes.as_chunks::<2>().0.iter().all(|c| c[0] != 0);
        return if le { utf16(bytes, false) } else { None };
    }
    let controls = bytes.iter().filter(|&&b| b < 32 && !matches!(b, 9 | 10 | 12 | 13 | 27)).count();
    if controls * 50 > bytes.len() {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some((s.to_string(), Encoding::Utf8)),
        Err(e) if truncated && e.error_len().is_none() => {
            Some((String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned(), Encoding::Utf8))
        }
        Err(_) => Some((bytes.iter().map(|&b| b as char).collect(), Encoding::Ansi)),
    }
}

fn text(path: &Path, max_bytes: usize, cancel: &CancelToken) -> Option<Preview> {
    let limit = max_bytes.min(MAX_TEXT);
    let mut file = std::fs::File::open(path).ok()?;
    let mut data = vec![0u8; limit + 1];
    let mut filled = 0;
    while filled < data.len() {
        if cancel.is_cancelled() {
            return Some(Preview::None);
        }
        let end = data.len().min(filled + 16 * 1024);
        match file.read(&mut data[filled..end]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(_) => return None,
        }
    }
    let truncated = filled > limit;
    data.truncate(filled.min(limit));
    let (content, encoding) = decode_text(&data, truncated)?;
    Some(Preview::Text { content, truncated, encoding })
}

/// Windows picks the codec by content, so the name alone does not limit what gets decoded.
fn is_image_content(path: &Path) -> bool {
    let mut head = [0u8; 12];
    if std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_err() {
        return false;
    }
    let starts = |magic: &[u8]| head.starts_with(magic);
    starts(b"\x89PNG\r\n\x1a\n")
        || starts(b"\xFF\xD8\xFF")
        || starts(b"GIF87a")
        || starts(b"GIF89a")
        || starts(b"BM")
        || (starts(b"RIFF") && &head[8..] == b"WEBP")
        || starts(&[0, 0, 1, 0])
}

/// The shell takes a parsing name as it is: `%NAME%` in a file name is not expanded.
fn image(path: &Path) -> Option<Preview> {
    let _com = ComGuard::new();
    let name = wide(path);
    // SAFETY: NUL terminated name; the bitmap is owned by take_hbitmap.
    let pixels = unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None).ok()?;
        let size = SIZE { cx: IMAGE_SIDE, cy: IMAGE_SIDE };
        take_hbitmap(factory.GetImage(size, SIIGBF_THUMBNAILONLY).ok()?)?
    };
    Some(Preview::Image(pixels))
}

fn folder(path: &Path, cancel: &CancelToken) -> Option<Preview> {
    let (mut files, mut dirs) = (0, 0);
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(path).ok()?.take(SCAN_LIMIT).flatten() {
        if cancel.is_cancelled() {
            return Some(Preview::None);
        }
        // From the directory listing, no extra file access.
        let is_dir = entry.metadata().is_ok_and(|m| m.file_attributes() & 0x10 != 0);
        if is_dir {
            dirs += 1;
        } else {
            files += 1;
        }
        entries.push(FolderEntry { name: entry.file_name().to_string_lossy().into_owned(), is_dir });
    }
    entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
    entries.truncate(SHOWN_ENTRIES);
    Some(Preview::Folder { entries, files, dirs })
}

/// `allow_network` permits reading network files and downloading cloud placeholders.
pub fn preview(path: &Path, max_bytes: usize, allow_network: bool, cancel: &CancelToken) -> Preview {
    let unread = Info { size: None, modified: None, attributes: 0, offline: true };
    // Not even the metadata of a remote path is asked for; devices and pipes are never opened.
    if !allow_network && is_remote(path) {
        return Preview::Info(unread);
    }
    if cancel.is_cancelled() || path.to_string_lossy().starts_with(r"\\.\") {
        return Preview::None;
    }
    let info = |meta: &std::fs::Metadata, offline| {
        Preview::Info(Info {
            size: (meta.file_attributes() & 0x10 == 0).then_some(meta.len()),
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64),
            attributes: meta.file_attributes(),
            offline,
        })
    };
    // Before anything that would follow a link, also one in a parent folder.
    if !allow_network {
        match reach(path, false) {
            Reach::Here(_) => {}
            Reach::Cloud(Some(own)) => return info(&own, true),
            Reach::Cloud(None) | Reach::Away => return Preview::Info(unread),
            Reach::Missing => return Preview::None,
        }
    }
    let Ok(own) = std::fs::symlink_metadata(path) else { return Preview::None };
    let Ok(meta) = std::fs::metadata(path) else { return info(&own, false) };
    if meta.is_dir() {
        return folder(path, cancel).unwrap_or_else(|| info(&meta, false));
    }
    if !meta.is_file() {
        return info(&meta, false);
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // Thumbnails are decoded in this process by the Windows codecs, from files nobody vouched for:
    // only common formats, up to MAX_IMAGE_FILE. Isolating the decoder is not done.
    let is_image = IMAGE_TYPES.contains(&ext.as_str());
    let content = if !is_image {
        text(path, max_bytes, cancel)
    } else if meta.len() <= MAX_IMAGE_FILE && is_image_content(path) {
        image(path)
    } else {
        None
    };
    if cancel.is_cancelled() {
        return Preview::None;
    }
    content.unwrap_or_else(|| info(&meta, false))
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{file_link, junction, unassigned_drive, TempDir};
    use super::*;

    #[test]
    fn decoding() {
        let ok = |b: &[u8], t: bool| decode_text(b, t).expect("text");
        assert_eq!(ok("héllo\r\n".as_bytes(), false), ("héllo\r\n".into(), Encoding::Utf8));
        assert_eq!(ok(b"\xEF\xBB\xBFa", false), ("a".into(), Encoding::Utf8));
        assert_eq!(ok(b"\xFF\xFEa\0b\0", false), ("ab".into(), Encoding::Utf16Le));
        assert_eq!(ok(b"\xFE\xFF\0a\0b", false), ("ab".into(), Encoding::Utf16Be));
        assert_eq!(ok(b"a\0b\0c\0", false), ("abc".into(), Encoding::Utf16Le));
        assert_eq!(ok(b"caf\xE9 x", false), ("café x".into(), Encoding::Ansi));
        assert_eq!(ok(b"ab\xC3", true), ("ab".into(), Encoding::Utf8));
        assert_eq!(ok(b"", false).0, "");
        assert!(decode_text(b"MZ\x90\0\x03\0\0\0\x04\0\0\0", false).is_none());
        assert!(decode_text(b"\x01\x02\x03abc", false).is_none());
    }

    #[test]
    fn a_linked_parent_folder_is_not_followed_away() {
        let dir = TempDir::new("preview-links");
        let never = CancelToken::never();
        let get = |p: &Path| preview(p, 100, false, &never);
        let unread = |p: &Path| matches!(get(p), Preview::Info(Info { size: None, offline: true, .. }));
        std::fs::create_dir(dir.path().join("real")).expect("folder");
        std::fs::write(dir.path().join(r"real\x.txt"), "text").expect("write");
        // Windows would read `real` here and another folder on the way to a file below it.
        assert!(unread(&dir.path().join(r"real \x.txt")));
        let at = |name: &str| dir.path().join(name);
        junction(&at("near"), &at("real"));
        assert!(matches!(get(&at(r"near\x.txt")), Preview::Text { .. }));
        if let Some(d) = unassigned_drive() {
            junction(&at("d"), Path::new(&format!(r"{d}:\s")));
            assert!(unread(&at(r"d\x.txt")));
            if file_link(&at("readme.txt"), Path::new(r"d\x.txt")) {
                assert!(unread(&at("readme.txt")));
            }
        }
    }

    #[test]
    fn previews_in_temp() {
        let dir = TempDir::new("preview");
        let never = CancelToken::never();
        let get = |p: &Path| preview(p, 1 << 20, false, &never);
        let big = dir.path().join("big.log");
        std::fs::write(&big, vec![b'a'; MAX_TEXT + 10]).expect("write");
        let Preview::Text { content, truncated, .. } = get(&big) else { panic!("text") };
        assert!(truncated && content.len() == MAX_TEXT);
        let bin = dir.path().join("x.bin");
        std::fs::write(&bin, [0u8; 100]).expect("write");
        assert!(matches!(get(&bin), Preview::Info(Info { size: Some(100), offline: false, .. })));
        std::fs::create_dir(dir.path().join("zsub")).expect("mkdir");
        let Preview::Folder { entries, files, dirs } = get(dir.path()) else { panic!("folder") };
        assert_eq!((files, dirs, entries[0].name.as_str()), (2, 1, "zsub"));
        // A 2x2 24 bit bitmap.
        let mut bmp = b"BM".to_vec();
        for v in [70u32, 0, 54, 40, 2, 2, 0x0018_0001, 0, 16, 0, 0, 0, 0] {
            bmp.extend(v.to_le_bytes());
        }
        bmp.extend([0x80; 16]);
        let pic = dir.path().join("p.bmp");
        std::fs::write(&pic, bmp).expect("write");
        let shown = get(&pic);
        assert!(matches!(shown, Preview::Image(_)), "{shown:?}");
        // `%` in a name is only a character here, also when it spells a variable.
        for name in ["50% off.bmp", "%OS%.bmp"] {
            std::fs::copy(&pic, dir.path().join(name)).expect("copy");
            assert!(matches!(get(&dir.path().join(name)), Preview::Image(_)), "{name}");
        }
        // The same picture under a type outside the list is not decoded.
        let tif = dir.path().join("p.tif");
        std::fs::copy(&pic, &tif).expect("copy");
        assert!(!matches!(get(&tif), Preview::Image(_)));
        // Nor is another format under an allowed name: the start of a TIFF file.
        let disguised = dir.path().join("t.png");
        std::fs::write(&disguised, b"II*\0\x08\0\0\0\0\0\0\0\0\0").expect("write");
        assert!(!is_image_content(&disguised) && is_image_content(&pic));
        assert!(!matches!(get(&disguised), Preview::Image(_)));
        assert!(matches!(
            get(Path::new(r"\\no-such-host\s\f.txt")),
            Preview::Info(Info { offline: true, .. })
        ));
        assert_eq!(get(&dir.path().join("missing")), Preview::None);
        let source = search_core::cancel::CancelSource::default();
        let old = source.next();
        source.next();
        assert_eq!(preview(&big, 100, false, &old), Preview::None);
    }
}
