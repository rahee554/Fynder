//! Immutable snapshot of one volume: a memory-mapped struct of arrays.
//!
//! Records are stored in folder pre-order, record 0 is the root. Hence a parent always precedes its
//! children and a subtree is the contiguous range `i..end[i]`. Names are WTF-8, each followed by a
//! NUL, once folded (searched) and once as on disk (only touched for display).
//!
//! The file is valid only once its header is written, which happens after all content was flushed.
//! A snapshot is never modified afterwards; its successor gets a new file name.
use crate::provider::Cursor;
use memmap2::Mmap;
use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const NONE: u32 = u32::MAX;
const MAGIC: u64 = u64::from_le_bytes(*b"SWFTIDX1");
const VERSION: u64 = 1;
const ALIGN: usize = 64;
const HEADER_WORDS: usize = 48;
const HEADER_LEN: usize = HEADER_WORDS * 8;

/// Sections in file order.
#[derive(Clone, Copy)]
#[repr(usize)]
enum Sect {
    NameOff,
    Parent,
    End,
    Modified,
    Size,
    Mask,
    Ext,
    Flags,
    Bias,
    Id,
    ById,
    Folded,
    Names,
    ExtOff,
    ExtText,
}
const SECTIONS: usize = 15;

// Header words.
const W_MAGIC: usize = 0;
const W_VERSION: usize = 1;
const W_COUNT: usize = 2;
const W_KEY: usize = 3;
const W_ROOT_ID: usize = 4;
const W_HAS_CURSOR: usize = 5;
const W_JOURNAL: usize = 6;
const W_NEXT: usize = 7;
const W_BUILT: usize = 8;
const W_RULES: usize = 9;
const W_CONTENT_SUM: usize = 10;
const W_FILE_LEN: usize = 11;
const W_SECT: usize = 12; // offset, length per section
const W_HEADER_SUM: usize = HEADER_WORDS - 1;

/// Column data for a new snapshot; all columns have one element per record, `name_off` one more.
#[derive(Default)]
pub struct Columns {
    pub name_off: Vec<u32>,
    pub parent: Vec<u32>,
    pub end: Vec<u32>,
    pub modified: Vec<u32>,
    pub size: Vec<u32>,
    pub mask: Vec<u32>,
    pub ext: Vec<u16>,
    pub flags: Vec<u8>,
    pub bias: Vec<i8>,
    pub id: Vec<u64>,
    /// Record numbers ordered by id.
    pub by_id: Vec<u32>,
    pub folded: Vec<u8>,
    pub names: Vec<u8>,
    pub ext_off: Vec<u32>,
    pub ext_text: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Meta {
    pub key: u64,
    pub root_id: u64,
    pub cursor: Option<Cursor>,
    /// Unix seconds.
    pub built: i64,
    /// Hash of the exclusion rules used, so that changed rules trigger a rebuild.
    pub rules: u64,
}

pub struct Base {
    map: Option<Mmap>,
    path: PathBuf,
    delete_on_drop: AtomicBool,
    pub meta: Meta,
    count: usize,
    content_sum: u64,
    sect: [(usize, usize); SECTIONS],
}

/// All columns as slices; obtained once per search.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub name_off: &'a [u32],
    pub parent: &'a [u32],
    pub end: &'a [u32],
    pub modified: &'a [u32],
    pub size: &'a [u32],
    pub mask: &'a [u32],
    pub ext: &'a [u16],
    pub flags: &'a [u8],
    pub bias: &'a [i8],
    pub id: &'a [u64],
    pub by_id: &'a [u32],
    pub folded: &'a [u8],
    pub names: &'a [u8],
    pub ext_off: &'a [u32],
    pub ext_text: &'a [u8],
}

/// Integers without padding or invalid bit patterns.
trait Pod: Copy {}
impl Pod for u8 {}
impl Pod for i8 {}
impl Pod for u16 {}
impl Pod for u32 {}
impl Pod for u64 {}

fn bytes_of<T: Pod>(v: &[T]) -> &[u8] {
    // SAFETY: `Pod` types have no padding, and `u8` has no alignment requirement.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}

/// Not cryptographic; detects torn or damaged files. Feeds 8 byte words into four lanes.
pub fn checksum(mut seed: u64, data: &[u8]) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let word = |b: &[u8]| u64::from_le_bytes(b.try_into().unwrap_or([0; 8]));
    let mix = |h: u64, w: u64| (h ^ w).wrapping_mul(K).rotate_left(29);
    let mut lanes = [seed, seed ^ 1, seed ^ 2, seed ^ 3];
    let mut blocks = data.chunks_exact(32);
    for b in &mut blocks {
        for (l, w) in lanes.iter_mut().zip(b.chunks_exact(8)) {
            *l = mix(*l, word(w));
        }
    }
    for l in lanes {
        seed = mix(seed, l);
    }
    for b in blocks.remainder() {
        seed = mix(seed, *b as u64);
    }
    mix(seed, data.len() as u64)
}

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("index snapshot: {what}"))
}

/// Writes a complete snapshot to `path` and maps it.
pub fn write(path: &Path, meta: &Meta, c: &Columns) -> io::Result<Base> {
    let sections: [&[u8]; SECTIONS] = [
        bytes_of(&c.name_off),
        bytes_of(&c.parent),
        bytes_of(&c.end),
        bytes_of(&c.modified),
        bytes_of(&c.size),
        bytes_of(&c.mask),
        bytes_of(&c.ext),
        bytes_of(&c.flags),
        bytes_of(&c.bias),
        bytes_of(&c.id),
        bytes_of(&c.by_id),
        &c.folded,
        &c.names,
        bytes_of(&c.ext_off),
        &c.ext_text,
    ];
    let mut words = [0u64; HEADER_WORDS];
    let mut at = HEADER_LEN;
    let mut sum = 0;
    let mut file = File::options().read(true).write(true).create(true).truncate(true).open(path)?;
    file.write_all(&[0u8; HEADER_LEN])?;
    for (i, s) in sections.iter().enumerate() {
        words[W_SECT + 2 * i] = at as u64;
        words[W_SECT + 2 * i + 1] = s.len() as u64;
        file.write_all(s)?;
        sum = checksum(sum, s);
        let pad = s.len().next_multiple_of(ALIGN) - s.len();
        file.write_all(&[0u8; ALIGN][..pad])?;
        at += s.len() + pad;
    }
    words[W_MAGIC] = MAGIC;
    words[W_VERSION] = VERSION;
    words[W_COUNT] = c.parent.len() as u64;
    words[W_KEY] = meta.key;
    words[W_ROOT_ID] = meta.root_id;
    if let Some(cur) = meta.cursor {
        words[W_HAS_CURSOR] = 1;
        words[W_JOURNAL] = cur.journal_id;
        words[W_NEXT] = cur.next as u64;
    }
    words[W_BUILT] = meta.built as u64;
    words[W_RULES] = meta.rules;
    words[W_CONTENT_SUM] = sum;
    words[W_FILE_LEN] = at as u64;
    words[W_HEADER_SUM] = checksum(0, bytes_of(&words[..W_HEADER_SUM]));
    file.sync_data()?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(bytes_of(&words))?;
    file.sync_data()?;
    drop(file);
    Base::open(path)
}

impl Base {
    /// Maps and validates the header and section layout. Content is verified by [`Base::verify`];
    /// until then every accessor is bounds checked, so damage can only give wrong names.
    pub fn open(path: &Path) -> io::Result<Base> {
        let mut opts = File::options();
        opts.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_SHARE_READ | FILE_SHARE_DELETE: nobody can write while it is mapped.
            opts.share_mode(1 | 4);
        }
        let file = opts.open(path)?;
        // SAFETY: the share mode keeps other processes from changing or truncating the file, and
        // this process never writes to a finished snapshot.
        let map = unsafe { Mmap::map(&file)? };
        if map.len() < HEADER_LEN {
            return Err(corrupt("too short"));
        }
        let mut words = [0u64; HEADER_WORDS];
        for (w, b) in words.iter_mut().zip(map.chunks_exact(8)) {
            *w = u64::from_le_bytes(b.try_into().unwrap_or([0; 8]));
        }
        if words[W_MAGIC] != MAGIC || words[W_VERSION] != VERSION {
            return Err(corrupt("unknown format"));
        }
        if words[W_HEADER_SUM] != checksum(0, bytes_of(&words[..W_HEADER_SUM])) {
            return Err(corrupt("header damaged"));
        }
        let count = words[W_COUNT] as usize;
        if words[W_FILE_LEN] != map.len() as u64 || count == 0 || count >= NONE as usize {
            return Err(corrupt("wrong size"));
        }
        let widths = [4, 4, 4, 4, 4, 4, 2, 1, 1, 8, 4];
        let mut sect = [(0, 0); SECTIONS];
        for (i, s) in sect.iter_mut().enumerate() {
            let (off, len) = (words[W_SECT + 2 * i] as usize, words[W_SECT + 2 * i + 1] as usize);
            let fits = off.checked_add(len).is_some_and(|e| e <= map.len());
            let expected = widths.get(i).map(|w| w * (count + usize::from(i == Sect::NameOff as usize)));
            if !fits || off % ALIGN != 0 || expected.is_some_and(|e| e != len) {
                return Err(corrupt("bad section"));
            }
            *s = (off, len);
        }
        if sect[Sect::Folded as usize].1 != sect[Sect::Names as usize].1 {
            return Err(corrupt("name sections differ"));
        }
        let cursor = (words[W_HAS_CURSOR] == 1)
            .then(|| Cursor { journal_id: words[W_JOURNAL], next: words[W_NEXT] as i64 });
        Ok(Base {
            map: Some(map),
            path: path.to_path_buf(),
            delete_on_drop: AtomicBool::new(false),
            meta: Meta {
                key: words[W_KEY],
                root_id: words[W_ROOT_ID],
                cursor,
                built: words[W_BUILT] as i64,
                rules: words[W_RULES],
            },
            count,
            content_sum: words[W_CONTENT_SUM],
            sect,
        })
    }

    /// Reads everything once and compares the checksum.
    pub fn verify(&self) -> bool {
        let sum = (0..SECTIONS).fold(0, |s, i| checksum(s, self.bytes(i)));
        sum == self.content_sum
    }

    pub fn len(&self) -> usize {
        self.count
    }

    /// Size of the file on disk.
    pub fn file_len(&self) -> usize {
        self.map.as_ref().map_or(0, |m| m.len())
    }

    /// Deletes the file once the last user is gone.
    pub fn retire(&self) {
        self.delete_on_drop.store(true, Ordering::Relaxed);
    }

    fn bytes(&self, s: usize) -> &[u8] {
        let (off, len) = self.sect[s];
        self.map.as_ref().and_then(|m| m.get(off..off + len)).unwrap_or(&[])
    }

    fn col<T: Pod>(&self, s: Sect) -> &[T] {
        let b = self.bytes(s as usize);
        debug_assert_eq!(b.as_ptr() as usize % std::mem::align_of::<T>(), 0);
        // SAFETY: sections start 64-byte aligned in a page aligned map (checked in `open`), the
        // length is rounded down to whole elements, and `Pod` types accept every bit pattern.
        unsafe { std::slice::from_raw_parts(b.as_ptr().cast(), b.len() / size_of::<T>()) }
    }

    pub fn view(&self) -> View<'_> {
        View {
            name_off: self.col(Sect::NameOff),
            parent: self.col(Sect::Parent),
            end: self.col(Sect::End),
            modified: self.col(Sect::Modified),
            size: self.col(Sect::Size),
            mask: self.col(Sect::Mask),
            ext: self.col(Sect::Ext),
            flags: self.col(Sect::Flags),
            bias: self.col(Sect::Bias),
            id: self.col(Sect::Id),
            by_id: self.col(Sect::ById),
            folded: self.col(Sect::Folded),
            names: self.col(Sect::Names),
            ext_off: self.col(Sect::ExtOff),
            ext_text: self.col(Sect::ExtText),
        }
    }
}

impl Drop for Base {
    fn drop(&mut self) {
        self.map = None;
        if self.delete_on_drop.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl<'a> View<'a> {
    pub fn len(&self) -> usize {
        self.parent.len()
    }
    #[inline]
    pub fn name_range(&self, i: usize) -> (usize, usize) {
        match (self.name_off.get(i), self.name_off.get(i + 1)) {
            (Some(&a), Some(&b)) if b > a && b as usize <= self.folded.len() => (a as usize, b as usize - 1),
            _ => (0, 0),
        }
    }
    #[inline]
    pub fn folded(&self, i: usize) -> &'a [u8] {
        let (a, b) = self.name_range(i);
        &self.folded[a..b]
    }
    #[inline]
    pub fn name(&self, i: usize) -> &'a [u8] {
        let (a, b) = self.name_range(i);
        &self.names[a..b]
    }
    /// Subtree of `i` as a record range, `i` included.
    pub fn subtree(&self, i: usize) -> std::ops::Range<usize> {
        let end = self.end.get(i).map_or(i, |&e| e as usize);
        i..end.clamp(i + 1, self.len().max(i + 1))
    }
    /// Records with this id; more than one for hard links.
    pub fn find_id(&self, id: u64) -> impl Iterator<Item = u32> + 'a {
        let v = *self;
        let key = move |r: &u32| v.id.get(*r as usize).copied().unwrap_or(u64::MAX);
        let start = v.by_id.partition_point(|r| key(r) < id);
        v.by_id[start..].iter().copied().take_while(move |r| key(r) == id)
    }
    pub fn ext_text(&self, e: usize) -> &'a [u8] {
        match (self.ext_off.get(e), self.ext_off.get(e + 1)) {
            (Some(&a), Some(&b)) => self.ext_text.get(a as usize..b as usize).unwrap_or(&[]),
            _ => &[],
        }
    }
    pub fn ext_count(&self) -> usize {
        self.ext_off.len().saturating_sub(1)
    }
}

const BIG: u32 = 1 << 31;

/// Sizes below 2 GiB are exact, larger ones are rounded up to KiB.
pub fn pack_size(s: Option<u64>) -> u32 {
    match s {
        None => NONE,
        Some(s) if s < BIG as u64 => s as u32,
        Some(s) => BIG | s.div_ceil(1024).min(BIG as u64 - 2) as u32,
    }
}
pub fn unpack_size(p: u32) -> Option<u64> {
    match p {
        NONE => None,
        p if p < BIG => Some(p as u64),
        p => Some((p & !BIG) as u64 * 1024),
    }
}
/// 0 means unknown.
pub fn pack_time(t: Option<i64>) -> u32 {
    t.map_or(0, |t| t.clamp(1, u32::MAX as i64) as u32)
}
pub fn unpack_time(p: u32) -> Option<i64> {
    (p != 0).then_some(p as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_and_time_packing() {
        for s in [0, 1, 4096, (1 << 31) - 1] {
            assert_eq!(unpack_size(pack_size(Some(s))), Some(s));
        }
        let big = 5_000_000_001u64;
        let back = unpack_size(pack_size(Some(big))).unwrap();
        assert!(back >= big && back - big < 1024);
        assert_eq!(unpack_size(pack_size(Some(u64::MAX))), Some(((1u64 << 31) - 2) * 1024));
        assert_eq!(unpack_size(pack_size(None)), None);
        assert_eq!(unpack_time(pack_time(Some(-5))), Some(1));
        assert_eq!(unpack_time(pack_time(None)), None);
    }
    #[test]
    fn checksum_sees_single_bit_flips() {
        let mut d = vec![7u8; 1000];
        let a = checksum(0, &d);
        for i in [0, 31, 32, 999] {
            d[i] ^= 1;
            assert_ne!(checksum(0, &d), a);
            d[i] ^= 1;
        }
        assert_eq!(checksum(0, &d), a);
    }
}
