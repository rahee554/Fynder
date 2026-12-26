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
use rayon::prelude::*;
use search_core::pinyin;
use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::OnceLock;
use std::thread::JoinHandle;

pub const NONE: u32 = u32::MAX;
const MAGIC: u64 = u64::from_le_bytes(*b"FYNDIDX1");
/// 2: older snapshots may hold names from a turbo scan that this user may not list.
/// 3: sections are written one by one and checksummed in blocks.
/// 4: closed folders and program packages (two record flags); older indexes hold their content.
const VERSION: u64 = 4;
/// The oldest format that still can be read: 4 only added flags. Its rules never equal the present ones,
/// so it serves searches until the next scan has replaced it.
const OLDEST: u64 = 3;
/// The content checksum is taken over blocks of this size.
const BLOCK: usize = 1 << 20;
/// Elements that [`Writer::gather`] makes and writes together.
const PIECE: usize = 64 * 1024;
const ALIGN: usize = 64;
const HEADER_WORDS: usize = 48;
const HEADER_LEN: usize = HEADER_WORDS * 8;

/// Sections, by their place in the header table. The file holds them in the order they were made.
#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Sect {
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
    /// Record numbers ordered by id.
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
    /// See [`Base::han_blocks`]; not part of the file.
    han: OnceLock<Vec<bool>>,
    /// See [`NameMap`]; not part of the file.
    map_of_names: OnceLock<NameMap>,
}

/// Which three-letter pieces the names of each block of records have, as one small Bloom filter per
/// block. A search leaves out the blocks that can not hold its text: they are not read from the disk
/// again after Windows took their memory. About 1 byte per record.
pub struct NameMap {
    bits: Vec<[u64; MAP_WORDS]>,
}

/// Records per filter. A folder and what is in it lie together, so a block has few different pieces.
pub const MAP_BLOCK: u32 = 1024;
const MAP_WORDS: usize = 128;

/// Bit of a piece in a filter.
#[inline]
fn piece_bit(a: u8, b: u8, c: u8) -> (usize, u64) {
    let h = u32::from_le_bytes([a, b, c, 0]).wrapping_mul(0x9E37_79B1) >> 19;
    (h as usize / 64, 1 << (h % 64))
}

impl NameMap {
    fn new(v: &View) -> NameMap {
        let n = v.name_off.len().saturating_sub(1);
        let block = MAP_BLOCK as usize;
        let at = |record: usize| v.name_off.get(record.min(n)).map(|&o| o as usize);
        let filter = |b: usize| {
            let names = at(b * block).zip(at((b + 1) * block));
            let Some(names) = names.and_then(|(from, to)| v.folded.get(from..to)) else {
                return [u64::MAX; MAP_WORDS];
            };
            let mut bits = [0u64; MAP_WORDS];
            for w in names.windows(3) {
                let (word, bit) = piece_bit(w[0], w[1], w[2]);
                bits[word] |= bit;
            }
            bits
        };
        NameMap { bits: (0..n.div_ceil(block)).map(filter).collect() }
    }

    /// The parts of `range` whose names may contain `text`; everything for a text below three bytes.
    pub fn parts(&self, range: Range<u32>, text: &[u8], mut found: impl FnMut(Range<u32>)) {
        let wanted: Vec<(usize, u64)> = text.windows(3).map(|w| piece_bit(w[0], w[1], w[2])).collect();
        let may = |block: u32| {
            let bits = self.bits.get(block as usize);
            bits.is_none_or(|bits| wanted.iter().all(|&(word, bit)| bits[word] & bit != 0))
        };
        // Neighbours are handed out in one piece.
        let mut open: Option<Range<u32>> = None;
        let mut from = range.start;
        while from < range.end {
            let to = (from / MAP_BLOCK + 1).saturating_mul(MAP_BLOCK).min(range.end);
            if may(from / MAP_BLOCK) {
                open = Some(open.map_or(from, |r| r.start)..to);
            } else if let Some(r) = open.take() {
                found(r);
            }
            from = to;
        }
        open.into_iter().for_each(found);
    }
}

/// Records per entry of [`Base::han_blocks`].
pub const HAN_BLOCK: u32 = 4096;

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
pub trait Pod: Copy {}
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
    let mix = |h: u64, w: u64| (h ^ w).wrapping_mul(K).rotate_left(29);
    let mut lanes = [seed, seed ^ 1, seed ^ 2, seed ^ 3];
    let (blocks, rest) = data.as_chunks::<32>();
    for b in blocks {
        for (l, w) in lanes.iter_mut().zip(b.as_chunks::<8>().0) {
            *l = mix(*l, u64::from_le_bytes(*w));
        }
    }
    for l in lanes {
        seed = mix(seed, l);
    }
    for b in rest {
        seed = mix(seed, *b as u64);
    }
    mix(seed, data.len() as u64)
}

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("index snapshot: {what}"))
}

/// The sums of all sections, in the order of the header table.
fn content_sum(sums: impl IntoIterator<Item = u64>) -> u64 {
    sums.into_iter().fold(0, |s, part| checksum(s, &part.to_le_bytes()))
}

fn section_sum(data: &[u8]) -> u64 {
    data.chunks(BLOCK).fold(0, checksum)
}

/// A block on its way to the file, with the section whose sum it goes into; padding has none.
type Block = (Option<usize>, Vec<u8>);

/// Sums and writes the blocks on a thread of its own, while the next ones are made. Used blocks go
/// back to be filled again.
fn write_blocks(
    mut file: File,
    blocks: Receiver<Block>,
    used: Sender<Vec<u8>>,
) -> io::Result<(File, [u64; SECTIONS])> {
    let mut sums = [0; SECTIONS];
    let mut done = Ok(());
    for (section, mut block) in blocks {
        if let Some(s) = section {
            sums[s] = checksum(sums[s], &block);
        }
        // After an error the rest is only taken off the queue; `finish` reports it.
        if done.is_ok() {
            done = file.write_all(&block);
        }
        block.clear();
        let _ = used.send(block);
    }
    done.map(|()| (file, sums))
}

/// Writes a new snapshot section by section, so that no section needs to be in memory as a whole.
/// The file is valid only after [`Writer::finish`].
pub struct Writer {
    blocks: SyncSender<Block>,
    used: Receiver<Vec<u8>>,
    thread: JoinHandle<io::Result<(File, [u64; SECTIONS])>>,
    path: PathBuf,
    /// Position of the next byte.
    at: usize,
    /// Bytes of the open section that are not yet a full block.
    block: Vec<u8>,
    open: usize,
    words: [u64; HEADER_WORDS],
}

impl Writer {
    pub fn create(path: &Path) -> io::Result<Writer> {
        let mut file = File::options().read(true).write(true).create(true).truncate(true).open(path)?;
        file.write_all(&[0u8; HEADER_LEN])?;
        let (blocks, queued) = sync_channel(2);
        let (back, used) = channel();
        let thread = std::thread::Builder::new()
            .name("index-write".into())
            .spawn(move || write_blocks(file, queued, back))?;
        Ok(Writer {
            blocks,
            used,
            thread,
            path: path.to_path_buf(),
            at: HEADER_LEN,
            block: Vec::with_capacity(BLOCK),
            open: 0,
            words: [0; HEADER_WORDS],
        })
    }

    pub fn begin(&mut self, s: Sect) {
        self.open = s as usize;
        self.words[W_SECT + 2 * self.open] = self.at as u64;
    }

    /// Adds to the open section.
    pub fn push<T: Pod>(&mut self, data: &[T]) -> io::Result<()> {
        let mut bytes = bytes_of(data);
        while !bytes.is_empty() {
            let (now, later) = bytes.split_at(bytes.len().min(BLOCK - self.block.len()));
            self.block.extend_from_slice(now);
            bytes = later;
            if self.block.len() == BLOCK {
                self.flush()?;
            }
        }
        Ok(())
    }

    fn send(&mut self, section: Option<usize>, block: Vec<u8>) -> io::Result<()> {
        self.at += block.len();
        self.blocks.send((section, block)).map_err(|_| io::Error::other("index writer stopped"))
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.block.is_empty() {
            return Ok(());
        }
        let next = self.used.try_recv().unwrap_or_else(|_| Vec::with_capacity(BLOCK));
        let block = std::mem::replace(&mut self.block, next);
        self.words[W_SECT + 2 * self.open + 1] += block.len() as u64;
        self.send(Some(self.open), block)
    }

    pub fn end(&mut self) -> io::Result<()> {
        self.flush()?;
        let pad = self.at.next_multiple_of(ALIGN) - self.at;
        self.send(None, vec![0; pad])
    }

    pub fn section<T: Pod>(&mut self, s: Sect, data: &[T]) -> io::Result<()> {
        self.begin(s);
        self.push(data)?;
        self.end()
    }

    /// A section with `value(node)` for each node in `order`.
    pub fn gather<T: Pod + Default + Send>(
        &mut self,
        s: Sect,
        order: &[u32],
        value: impl Fn(u32) -> T + Sync,
    ) -> io::Result<()> {
        let mut piece = vec![T::default(); order.len().min(PIECE)];
        self.begin(s);
        for nodes in order.chunks(PIECE) {
            let out = &mut piece[..nodes.len()];
            out.par_iter_mut().zip(nodes).for_each(|(o, &node)| *o = value(node));
            self.push(out)?;
        }
        self.end()
    }

    /// Writes the header, which makes the file valid, and maps it.
    pub fn finish(self, meta: &Meta) -> io::Result<Base> {
        let Writer { blocks, thread, path, at, mut words, .. } = self;
        drop(blocks);
        let (mut file, sums) = thread.join().map_err(|_| io::Error::other("index writer failed"))??;
        words[W_MAGIC] = MAGIC;
        words[W_VERSION] = VERSION;
        words[W_COUNT] = words[W_SECT + 2 * Sect::Parent as usize + 1] / 4;
        words[W_KEY] = meta.key;
        words[W_ROOT_ID] = meta.root_id;
        if let Some(cur) = meta.cursor {
            words[W_HAS_CURSOR] = 1;
            words[W_JOURNAL] = cur.journal_id;
            words[W_NEXT] = cur.next as u64;
        }
        words[W_BUILT] = meta.built as u64;
        words[W_RULES] = meta.rules;
        words[W_CONTENT_SUM] = content_sum(sums);
        words[W_FILE_LEN] = at as u64;
        words[W_HEADER_SUM] = checksum(0, bytes_of(&words[..W_HEADER_SUM]));
        file.sync_data()?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(bytes_of(&words))?;
        file.sync_data()?;
        drop(file);
        Base::open(&path)
    }
}

impl Base {
    /// The map, once somebody has called [`Base::map_names`].
    pub fn name_map(&self) -> Option<&NameMap> {
        self.map_of_names.get()
    }

    /// Reads all names once. For background threads.
    pub fn map_names(&self) {
        self.map_of_names.get_or_init(|| NameMap::new(&self.view()));
    }

    /// Which blocks of [`HAN_BLOCK`] records may hold a name with a Chinese character. Looked for
    /// once, at the first search that needs it.
    pub fn han_blocks(&self) -> &[bool] {
        if let Some(known) = self.han.get() {
            return known;
        }
        let v = self.view();
        let n = v.name_off.len().saturating_sub(1);
        let block = HAN_BLOCK as usize;
        // Not inside `get_or_init`: while this thread waits for the other parts of the loop, rayon may
        // give it a second search, which would then wait for the first one on the same thread. Two
        // searches that meet here only look twice.
        let blocks: Vec<bool> = (0..n.div_ceil(block))
            .into_par_iter()
            .map(|b| {
                let at = |record: usize| v.name_off.get(record.min(n)).map(|&o| o as usize);
                let names = at(b * block).zip(at((b + 1) * block));
                names.and_then(|(from, to)| v.folded.get(from..to)).is_none_or(pinyin::has_han)
            })
            .collect();
        self.han.get_or_init(|| blocks)
    }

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
        for (w, b) in words.iter_mut().zip(map.as_chunks::<8>().0) {
            *w = u64::from_le_bytes(*b);
        }
        if words[W_MAGIC] != MAGIC || !(OLDEST..=VERSION).contains(&words[W_VERSION]) {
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
            han: OnceLock::new(),
            map_of_names: OnceLock::new(),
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
        content_sum((0..SECTIONS).map(|i| section_sum(self.bytes(i)))) == self.content_sum
    }

    pub fn len(&self) -> usize {
        self.count
    }

    /// Tells this snapshot apart from others that had its file name: saved changes belong to one.
    pub fn identity(&self) -> u64 {
        checksum(self.content_sum, &self.meta.built.to_le_bytes())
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

/// Makes the header sum right again after a test changed the header.
#[cfg(test)]
pub fn sign_header(file: &mut [u8]) {
    let words: Vec<u64> =
        file[..8 * W_HEADER_SUM].as_chunks::<8>().0.iter().map(|b| u64::from_le_bytes(*b)).collect();
    let sum = checksum(0, bytes_of(&words[..]));
    file[8 * W_HEADER_SUM..8 * W_HEADER_SUM + 8].copy_from_slice(&sum.to_le_bytes());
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
