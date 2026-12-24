//! Full scan straight from the Master File Table. Needs an elevated process.
use super::journal::Journal;
use super::{entry_flags, handle, u16_at, u32_at, u64_at, unix_time, win, EXTEND_RECORD, RECORD_MASK};
use index_engine::provider::{Cursor, RawEntry, ScanOutcome};
use search_core::{flags, CancelToken};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::sync::mpsc::sync_channel;
use windows::Win32::System::IO::DeviceIoControl;

const FSCTL_GET_NTFS_VOLUME_DATA: u32 = 0x0009_0064;
const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
const CHUNK: usize = 4 << 20;
/// NTFS applies the update sequence every 512 bytes whatever the sector size.
const STRIDE: usize = 512;
const FIRST_USER_RECORD: u64 = 16;

const ATTR_STANDARD_INFORMATION: u32 = 0x10;
const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_REPARSE_POINT: u32 = 0xC0;
const NAMESPACE_DOS: u8 = 2;
/// Compressed system files look like normal files to everything above the file system.
const TAG_WOF: u32 = 0x8000_0017;

#[derive(Clone, Copy)]
struct Geometry {
    cluster: u64,
    record: usize,
    mft_lcn: u64,
    mft_bytes: u64,
}

/// Receives entries, and for folders the volume's id of their security descriptor (0: unknown). The
/// names are not access checked, which is why this is not an `EntrySink`.
pub(super) trait RecordSink {
    fn push(&mut self, e: RawEntry<'_>, security: u32);
}

/// Random access to a volume. Offsets, lengths and buffers are cluster and page aligned.
trait ReadAt: Sync {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<()>;
}

impl ReadAt for std::fs::File {
    fn read_at(&self, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
        while !buf.is_empty() {
            let n = self.seek_read(buf, offset)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            buf = &mut buf[n..];
            offset += n as u64;
        }
        Ok(())
    }
}

/// Page aligned scratch space, as unbuffered reads require.
struct Aligned {
    raw: Vec<u8>,
    start: usize,
    len: usize,
}

impl Aligned {
    fn new(len: usize) -> Aligned {
        let raw = vec![0; len + 4096];
        let start = raw.as_ptr().align_offset(4096).min(4096);
        Aligned { raw, start, len }
    }
    fn get(&mut self) -> &mut [u8] {
        &mut self.raw[self.start..self.start + self.len]
    }
}

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("corrupt NTFS: {what}"))
}

/// Restores the two bytes at the end of every 512 byte block. False for a torn or foreign record.
fn fixup(record: &mut [u8]) -> bool {
    let (Some(offset), Some(count)) = (u16_at(record, 4), u16_at(record, 6)) else {
        return false;
    };
    let (offset, count) = (offset as usize, count as usize);
    if count == 0 || (count - 1) * STRIDE != record.len() || offset + count * 2 > STRIDE - 2 {
        return false;
    }
    let number = [record[offset], record[offset + 1]];
    for i in 1..count {
        let end = i * STRIDE - 2;
        if record[end..end + 2] != number {
            return false;
        }
        record.copy_within(offset + i * 2..offset + i * 2 + 2, end);
    }
    true
}

struct Attribute<'a> {
    kind: u32,
    named: bool,
    nonresident: bool,
    bytes: &'a [u8],
}

impl<'a> Attribute<'a> {
    fn value(&self) -> Option<&'a [u8]> {
        if self.nonresident {
            return None;
        }
        let len = u32_at(self.bytes, 16)? as usize;
        let at = u16_at(self.bytes, 20)? as usize;
        self.bytes.get(at..at.checked_add(len)?)
    }
    /// Mapping pairs of a non-resident attribute.
    fn runs(&self) -> Option<&'a [u8]> {
        if !self.nonresident {
            return None;
        }
        self.bytes.get(u16_at(self.bytes, 32)? as usize..)
    }
}

/// The attributes of a fixed-up record; stops at the end marker or the first bad length.
fn attributes(record: &[u8]) -> impl Iterator<Item = Attribute<'_>> {
    let used = u32_at(record, 24).map_or(0, |n| n as usize).min(record.len());
    let record = &record[..used];
    let mut at = u16_at(record, 20).map_or(used, usize::from);
    std::iter::from_fn(move || {
        let kind = u32_at(record, at)?;
        let len = u32_at(record, at.checked_add(4)?)? as usize;
        if kind == u32::MAX || len < 24 {
            return None;
        }
        let bytes = record.get(at..at.checked_add(len)?)?;
        at += len;
        Some(Attribute { kind, named: bytes[9] != 0, nonresident: bytes[8] != 0, bytes })
    })
}

/// What one file record says, or the merge of a base record and its extensions.
#[derive(Default)]
struct Node {
    /// Sequence number of the base record; 0 until it was seen.
    seq: u16,
    dir: bool,
    attributes: u32,
    /// From $STANDARD_INFORMATION; 0 when it has none (volumes older than NTFS 3.0).
    security: u32,
    modified: Option<i64>,
    size: Option<u64>,
    reparse_tag: u32,
    /// Parent reference and length of each name in `units`.
    names: Vec<(u64, usize)>,
    units: Vec<u16>,
}

impl Node {
    fn clear(&mut self) {
        self.names.clear();
        self.units.clear();
        (self.seq, self.dir, self.attributes, self.reparse_tag) = (0, false, 0, 0);
        (self.modified, self.size, self.security) = (None, None, 0);
    }

    /// Adds the attributes of one record. Returns whether it has an attribute list.
    fn add(&mut self, record: &[u8]) -> bool {
        let mut list = false;
        for a in attributes(record) {
            match a.kind {
                ATTR_STANDARD_INFORMATION => {
                    if let Some(v) = a.value() {
                        if let (Some(time), Some(attrs)) = (u64_at(v, 8), u32_at(v, 32)) {
                            self.modified = Some(unix_time(time));
                            self.attributes = attrs;
                            self.security = u32_at(v, 0x34).unwrap_or(0);
                        }
                    }
                }
                ATTR_ATTRIBUTE_LIST => list = true,
                ATTR_FILE_NAME => self.add_name(a.value()),
                ATTR_DATA if !a.named => {
                    self.size = match a.value() {
                        Some(v) => Some(v.len() as u64),
                        // only the first piece of a split attribute knows the size
                        None if a.nonresident && u64_at(a.bytes, 16) == Some(0) => u64_at(a.bytes, 48),
                        None => self.size,
                    }
                }
                ATTR_REPARSE_POINT => self.reparse_tag = a.value().and_then(|v| u32_at(v, 0)).unwrap_or(0),
                _ => {}
            }
        }
        list
    }

    fn add_name(&mut self, value: Option<&[u8]>) {
        let Some(v) = value else {
            return;
        };
        let (Some(parent), Some(&len), Some(&space)) = (u64_at(v, 0), v.get(64), v.get(65)) else {
            return;
        };
        let len = len as usize;
        let Some(name) = v.get(66..66 + len * 2) else {
            return;
        };
        if space == NAMESPACE_DOS || len == 0 {
            return;
        }
        self.units.extend(name.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)));
        self.names.push((parent, len));
    }

    /// Pushes one entry per name and returns how many.
    fn emit(&self, record: u64, sink: &mut dyn RecordSink) -> u64 {
        if record < FIRST_USER_RECORD {
            return 0;
        }
        let mut attributes = self.attributes;
        if self.reparse_tag == TAG_WOF {
            attributes &= !0x400;
        }
        let flags = entry_flags(attributes, self.dir);
        let size = if flags & flags::DIR != 0 { None } else { self.size };
        let (mut at, mut pushed) = (0, 0);
        for &(parent, len) in &self.names {
            let name = &self.units[at..at + len];
            at += len;
            if parent & RECORD_MASK == EXTEND_RECORD {
                continue;
            }
            let id = record | u64::from(self.seq) << 48;
            let e = RawEntry { id, parent, name, size, modified: self.modified, flags };
            sink.push(e, if self.dir { self.security } else { 0 });
            pushed += 1;
        }
        pushed
    }
}

/// Turns consecutive file records into entries, holding back those spread over several records.
#[derive(Default)]
struct Parser {
    node: Node,
    /// By base record number: merged data and the sequence its extensions expect.
    split: HashMap<u64, (Node, Option<u16>)>,
    record: u64,
    entries: u64,
    skipped: u64,
}

impl Parser {
    fn record(&mut self, bytes: &mut [u8], sink: &mut dyn RecordSink) {
        let number = self.record;
        self.record += 1;
        if bytes.get(..4) != Some(b"FILE") {
            // never used records are all zero
            self.skipped += u64::from(bytes.get(..4) == Some(b"BAAD"));
            return;
        }
        if !fixup(bytes) {
            self.skipped += 1;
            return;
        }
        let (Some(seq), Some(kind), Some(base)) = (u16_at(bytes, 16), u16_at(bytes, 22), u64_at(bytes, 32))
        else {
            return;
        };
        if kind & 1 == 0 {
            return;
        }
        if base != 0 {
            let split = self.split.entry(base & RECORD_MASK).or_default();
            split.1 = Some((base >> 48) as u16);
            split.0.add(bytes);
            return;
        }
        self.node.clear();
        let list = self.node.add(bytes);
        self.node.seq = seq;
        self.node.dir = kind & 2 != 0;
        if list || self.split.contains_key(&number) {
            let node = &mut self.split.entry(number).or_default().0;
            (node.seq, node.dir) = (seq, self.node.dir);
            node.add(bytes);
        } else {
            self.entries += self.node.emit(number, sink);
        }
    }

    fn finish(&mut self, sink: &mut dyn RecordSink) {
        for (number, (node, expected)) in std::mem::take(&mut self.split) {
            // no base record, or extensions left over from an earlier file in that slot
            if node.seq != 0 && expected.is_none_or(|e| e == node.seq) {
                self.entries += node.emit(number, sink);
            }
        }
    }
}

/// Decodes mapping pairs into `(first cluster on disk or None for a hole, clusters)`.
fn decode_runs(mut pairs: &[u8]) -> Option<Vec<(Option<u64>, u64)>> {
    let mut runs = Vec::new();
    let mut lcn = 0i64;
    while let Some((&header, rest)) = pairs.split_first() {
        if header == 0 {
            return Some(runs);
        }
        let (length_size, offset_size) = ((header & 15) as usize, (header >> 4) as usize);
        if length_size == 0 || length_size > 8 || offset_size > 8 {
            return None;
        }
        let bytes = rest.get(..length_size + offset_size)?;
        let le = |b: &[u8]| b.iter().rev().fold(0u64, |v, &x| v << 8 | u64::from(x));
        let length = le(&bytes[..length_size]);
        let start = if offset_size == 0 {
            None
        } else {
            let shift = 64 - 8 * offset_size as u32;
            let delta = (le(&bytes[length_size..]) << shift) as i64 >> shift;
            lcn = lcn.checked_add(delta)?;
            Some(u64::try_from(lcn).ok()?)
        };
        runs.push((start, length));
        pairs = &rest[length_size + offset_size..];
    }
    None
}

/// Byte extents `(disk offset, length)` of runs that cover the MFT, which has no holes.
fn extents(runs: &[(Option<u64>, u64)], cluster: u64) -> io::Result<Vec<(u64, u64)>> {
    runs.iter()
        .map(|&(lcn, count)| {
            let start = lcn?.checked_mul(cluster)?;
            let len = count.checked_mul(cluster)?;
            start.checked_add(len)?;
            Some((start, len))
        })
        .collect::<Option<_>>()
        .ok_or_else(|| corrupt("MFT run list"))
}

/// Reads `buf.len()` bytes at byte `offset` of a stream stored in `extents`.
fn read_stream(
    volume: &dyn ReadAt,
    cluster: u64,
    extents: &[(u64, u64)],
    offset: u64,
    buf: &mut [u8],
) -> io::Result<()> {
    let first = offset - offset % cluster;
    let span = (offset - first) as usize + buf.len();
    let mut whole = Aligned::new(span.next_multiple_of(cluster as usize));
    let mut position = 0;
    let mut done = 0;
    let data = whole.get();
    for &(start, len) in extents {
        let end = position + len;
        while done < data.len() && first + (done as u64) < end && first + done as u64 >= position {
            let inside = first + done as u64 - position;
            let n = (len - inside).min((data.len() - done) as u64) as usize;
            volume.read_at(&mut data[done..done + n], start + inside)?;
            done += n;
        }
        position = end;
    }
    if done < data.len() {
        return Err(corrupt("stream past its runs"));
    }
    buf.copy_from_slice(&data[(offset - first) as usize..][..buf.len()]);
    Ok(())
}

/// The extents of `$MFT` itself, following its attribute list when it is very fragmented.
fn mft_extents(volume: &dyn ReadAt, g: Geometry) -> io::Result<Vec<(u64, u64)>> {
    let start = g.mft_lcn.checked_mul(g.cluster).ok_or_else(|| corrupt("MFT position"))?;
    let mut record = vec![0; g.record];
    let head = [(start, (g.record as u64).next_multiple_of(g.cluster))];
    read_stream(volume, g.cluster, &head, 0, &mut record)?;
    if record.get(..4) != Some(b"FILE") || !fixup(&mut record) {
        return Err(corrupt("record 0"));
    }
    let data_runs = |record: &[u8], from_vcn: u64| {
        attributes(record)
            .find(|a| a.kind == ATTR_DATA && !a.named && u64_at(a.bytes, 16) == Some(from_vcn))
            .and_then(|a| decode_runs(a.runs()?))
    };
    let first = data_runs(&record, 0).ok_or_else(|| corrupt("$MFT has no data"))?;
    let mut found = extents(&first, g.cluster)?;

    let list = match attributes(&record).find(|a| a.kind == ATTR_ATTRIBUTE_LIST) {
        None => return Ok(found),
        Some(a) => match a.value() {
            Some(v) => v.to_vec(),
            None => {
                let size = u64_at(a.bytes, 48)
                    .filter(|&s| s <= 1 << 20)
                    .ok_or_else(|| corrupt("attribute list size"))?;
                let runs = a.runs().and_then(decode_runs).ok_or_else(|| corrupt("attribute list runs"))?;
                let mut bytes = vec![0; size as usize];
                read_stream(volume, g.cluster, &extents(&runs, g.cluster)?, 0, &mut bytes)?;
                bytes
            }
        },
    };
    let mut pieces = Vec::new();
    let mut rest = &list[..];
    while let (Some(kind), Some(len)) = (u32_at(rest, 0), u16_at(rest, 4)) {
        let len = len as usize;
        if len < 26 || len > rest.len() {
            break;
        }
        let number = u64_at(rest, 16).unwrap_or(0) & RECORD_MASK;
        if kind == ATTR_DATA && rest[6] == 0 && number != 0 {
            pieces.push((u64_at(rest, 8).unwrap_or(0), number));
        }
        rest = &rest[len..];
    }
    pieces.sort_unstable();
    // Each piece is described by a record that lies in the part of the MFT mapped so far.
    for (vcn, number) in pieces {
        let at = number.checked_mul(g.record as u64).ok_or_else(|| corrupt("extension record number"))?;
        read_stream(volume, g.cluster, &found, at, &mut record)?;
        if record.get(..4) != Some(b"FILE") || !fixup(&mut record) {
            return Err(corrupt("MFT extension record"));
        }
        let runs = data_runs(&record, vcn).ok_or_else(|| corrupt("MFT extension runs"))?;
        found.extend(extents(&runs, g.cluster)?);
    }
    Ok(found)
}

/// Reads the whole MFT: one thread reads ahead while this one parses.
fn scan_volume(
    volume: &dyn ReadAt,
    g: Geometry,
    sink: &mut dyn RecordSink,
    progress: &dyn Fn(u64),
    cancel: &CancelToken,
    cursor: Option<Cursor>,
) -> io::Result<ScanOutcome> {
    let extents = mft_extents(volume, g)?;
    let step = CHUNK.next_multiple_of(g.cluster as usize);
    let mut todo = g.mft_bytes;
    let mut chunks = Vec::new();
    for (start, len) in extents {
        let len = len.min(todo.next_multiple_of(g.cluster));
        let mut at = 0;
        while at < len {
            let n = (len - at).min(step as u64);
            let useful = n.min(todo);
            chunks.push((start + at, n as usize, useful as usize));
            todo -= useful;
            at += n;
        }
    }
    if todo > 0 {
        return Err(corrupt("MFT shorter than its valid length"));
    }

    let mut parser = Parser::default();
    let mut carry = Vec::with_capacity(g.record);
    let mut reported = 0;
    let complete = std::thread::scope(|s| -> io::Result<bool> {
        let (full, filled) = sync_channel::<io::Result<(Aligned, usize)>>(2);
        let (empty, spare) = sync_channel::<Aligned>(4);
        s.spawn(move || {
            for (offset, len, useful) in chunks {
                let mut buf = spare.try_recv().unwrap_or_else(|_| Aligned::new(step));
                let read = volume.read_at(&mut buf.get()[..len], offset);
                let failed = read.is_err();
                // the receiver is gone once parsing stops
                if full.send(read.map(|()| (buf, useful))).is_err() || failed {
                    break;
                }
            }
        });
        for chunk in filled {
            if cancel.is_cancelled() {
                return Ok(false);
            }
            let (mut buf, useful) = chunk?;
            let mut data = &mut buf.get()[..useful];
            // records larger than a cluster can straddle two chunks
            if !carry.is_empty() {
                let n = (g.record - carry.len()).min(data.len());
                carry.extend_from_slice(&data[..n]);
                data = &mut data[n..];
                if carry.len() == g.record {
                    parser.record(&mut carry, sink);
                    carry.clear();
                }
            }
            let mut records = data.chunks_exact_mut(g.record);
            for record in &mut records {
                parser.record(record, sink);
            }
            carry.extend_from_slice(&records.into_remainder()[..]);
            let _ = empty.try_send(buf);
            if parser.entries - reported >= 50_000 {
                reported = parser.entries;
                progress(reported);
            }
        }
        Ok(!cancel.is_cancelled())
    })?;
    if complete {
        parser.finish(sink);
        progress(parser.entries);
    }
    Ok(ScanOutcome { cursor, complete, skipped: parser.skipped })
}

fn geometry(volume_data: &[u8]) -> Option<Geometry> {
    let sector = u32_at(volume_data, 40)?;
    let cluster = u32_at(volume_data, 44)?;
    let record = u32_at(volume_data, 48)?;
    let power = |v: u32, min: u32, max: u32| v.is_power_of_two() && (min..=max).contains(&v);
    if !power(sector, 512, 4096) || !power(cluster, sector, 2 << 20) || !power(record, 512, 4096) {
        return None;
    }
    Some(Geometry {
        cluster: cluster.into(),
        record: record as usize,
        mft_bytes: u64_at(volume_data, 56).filter(|&n| n > 0 && n < 1 << 40)?,
        mft_lcn: u64_at(volume_data, 64)?,
    })
}

/// Enumerates every name on the volume of `root` (`C:`). Needs an elevated process: without one it
/// fails with `PermissionDenied`. Names are not access checked.
pub(super) fn scan_mft(
    root: &str,
    sink: &mut dyn RecordSink,
    progress: &dyn Fn(u64),
    cancel: &CancelToken,
) -> io::Result<ScanOutcome> {
    let letter = match root.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => *letter as char,
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let volume = OpenOptions::new()
        .read(true)
        .share_mode(7)
        .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN)
        .open(format!(r"\\.\{letter}:"))?;
    let mut data = [0u8; 128];
    let mut n = 0;
    // SAFETY: a synchronous request on an open handle writing at most `data.len()` bytes.
    unsafe {
        DeviceIoControl(
            handle(&volume),
            FSCTL_GET_NTFS_VOLUME_DATA,
            None,
            0,
            Some(data.as_mut_ptr() as *mut c_void),
            data.len() as u32,
            Some(&mut n),
            None,
        )
    }
    .map_err(win)?;
    let g = geometry(&data[..(n as usize).min(data.len())]).ok_or_else(|| corrupt("volume geometry"))?;
    // before the scan, so that changes made during it are replayed
    let cursor = Journal::open(root).and_then(|j| j.head()).ok();
    scan_volume(&volume, g, sink, progress, cancel, cursor)
}

#[cfg(test)]
mod tests {
    use super::super::testutil::XorShift;
    use super::*;
    use index_engine::provider::OwnedEntry;

    #[derive(Default)]
    struct Collect(Vec<OwnedEntry>, Vec<u32>);
    impl RecordSink for Collect {
        fn push(&mut self, e: RawEntry<'_>, security: u32) {
            self.1.push(security);
            self.0.push(OwnedEntry {
                id: e.id,
                parent: e.parent,
                name: e.name.to_vec(),
                size: e.size,
                modified: e.modified,
                flags: e.flags,
            });
        }
    }

    fn put(b: &mut [u8], at: usize, value: &[u8]) {
        b[at..at + value.len()].copy_from_slice(value);
    }

    fn resident(kind: u32, value: &[u8]) -> Vec<u8> {
        let len = (24 + value.len()).next_multiple_of(8);
        let mut a = vec![0; len];
        put(&mut a, 0, &kind.to_le_bytes());
        put(&mut a, 4, &(len as u32).to_le_bytes());
        put(&mut a, 16, &(value.len() as u32).to_le_bytes());
        put(&mut a, 20, &24u16.to_le_bytes());
        put(&mut a, 24, value);
        a
    }

    fn nonresident(kind: u32, vcn: u64, size: u64, pairs: &[u8]) -> Vec<u8> {
        let len = (64 + pairs.len() + 1).next_multiple_of(8);
        let mut a = vec![0; len];
        put(&mut a, 0, &kind.to_le_bytes());
        put(&mut a, 4, &(len as u32).to_le_bytes());
        a[8] = 1;
        put(&mut a, 16, &vcn.to_le_bytes());
        put(&mut a, 32, &64u16.to_le_bytes());
        put(&mut a, 48, &size.to_le_bytes());
        put(&mut a, 64, pairs);
        a
    }

    const MTIME: u64 = 133_000_000_000_000_000;

    fn standard(attributes: u32) -> Vec<u8> {
        let mut v = vec![0; 48];
        put(&mut v, 8, &MTIME.to_le_bytes());
        put(&mut v, 32, &attributes.to_le_bytes());
        resident(ATTR_STANDARD_INFORMATION, &v)
    }

    fn file_name(parent: u64, space: u8, name: &str) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut v = vec![0; 66];
        put(&mut v, 0, &parent.to_le_bytes());
        v[64] = units.len() as u8;
        v[65] = space;
        units.iter().for_each(|u| v.extend(u.to_le_bytes()));
        resident(ATTR_FILE_NAME, &v)
    }

    /// A 1024 byte record as on disk, update sequence applied.
    fn record(seq: u16, kind: u16, base: u64, attrs: &[Vec<u8>]) -> Vec<u8> {
        let mut r = vec![0; 1024];
        put(&mut r, 0, b"FILE");
        put(&mut r, 4, &48u16.to_le_bytes());
        put(&mut r, 6, &3u16.to_le_bytes());
        put(&mut r, 16, &seq.to_le_bytes());
        put(&mut r, 20, &56u16.to_le_bytes());
        put(&mut r, 22, &kind.to_le_bytes());
        put(&mut r, 32, &base.to_le_bytes());
        let mut at = 56;
        for a in attrs {
            put(&mut r, at, a);
            at += a.len();
        }
        put(&mut r, at, &u32::MAX.to_le_bytes());
        put(&mut r, 24, &(at as u32 + 8).to_le_bytes());
        put(&mut r, 48, &[7, 7]);
        for (i, end) in [510, 1022].into_iter().enumerate() {
            r.copy_within(end..end + 2, 50 + 2 * i);
            put(&mut r, end, &[7, 7]);
        }
        r
    }

    fn reference(number: u64, seq: u64) -> u64 {
        number | seq << 48
    }

    fn name(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    const ROOT: u64 = 5 | 5 << 48;

    #[test]
    fn fixup_restores_and_rejects_torn_records() {
        let mut r = record(1, 1, 0, &[]);
        r[1022] = 7;
        assert!(fixup(&mut r.clone()));
        r[510] = 8;
        assert!(!fixup(&mut r));
    }

    #[test]
    fn run_lists() {
        // 2 clusters at 0x100, 3 clusters 0x10 earlier, 4 sparse
        let runs = decode_runs(&[0x21, 2, 0x00, 0x01, 0x11, 3, 0xF0, 0x01, 4, 0]).unwrap();
        assert_eq!(runs, [(Some(0x100), 2), (Some(0xF0), 3), (None, 4)]);
        assert_eq!(decode_runs(&[0x11, 1, 0x80, 0]), None, "negative cluster");
        assert_eq!(decode_runs(&[0x11, 1]), None, "truncated");
        assert_eq!(decode_runs(&[0x99, 0]), None);
    }

    #[test]
    fn records_become_entries() {
        let records = [
            // 16: two hard links plus a DOS alias
            record(
                2,
                1,
                0,
                &[
                    standard(0x2),
                    file_name(ROOT, 1, "Long Name.txt"),
                    file_name(ROOT, NAMESPACE_DOS, "LONGNA~1.TXT"),
                    file_name(reference(17, 1), 0, "link"),
                    resident(ATTR_DATA, b"12345"),
                ],
            ),
            // 17: a junction
            record(1, 3, 0, &[standard(0x400), file_name(ROOT, 3, "dir")]),
            // 18: compressed system file, not a reparse point to us
            record(
                1,
                1,
                0,
                &[
                    standard(0x400),
                    file_name(ROOT, 3, "wof.exe"),
                    nonresident(ATTR_DATA, 0, 9_000_000, &[0x11, 1, 1]),
                    resident(ATTR_REPARSE_POINT, &TAG_WOF.to_le_bytes()),
                ],
            ),
            // 19: data lives in extension record 20
            record(
                4,
                1,
                0,
                &[standard(0x40_0000), resident(ATTR_ATTRIBUTE_LIST, &[0; 8]), file_name(ROOT, 3, "big.bin")],
            ),
            record(1, 1, reference(19, 4), &[nonresident(ATTR_DATA, 0, 77, &[0])]),
            // 21: deleted
            record(1, 0, 0, &[file_name(ROOT, 3, "deleted")]),
            // 22: child of $Extend
            record(1, 1, 0, &[file_name(reference(11, 11), 3, "$Quota")]),
            vec![0; 1024],
        ];
        let mut parser = Parser { record: 16, ..Default::default() };
        let mut got = Collect::default();
        for mut r in records {
            parser.record(&mut r, &mut got);
        }
        parser.finish(&mut got);
        let modified = Some(unix_time(MTIME));
        let entry =
            |id, parent, n: &str, size, f| OwnedEntry { id, parent, name: name(n), size, modified, flags: f };
        assert_eq!(
            got.0,
            [
                entry(reference(16, 2), ROOT, "Long Name.txt", Some(5), flags::HIDDEN),
                entry(reference(16, 2), reference(17, 1), "link", Some(5), flags::HIDDEN),
                entry(reference(17, 1), ROOT, "dir", None, flags::DIR | flags::REPARSE),
                entry(reference(18, 1), ROOT, "wof.exe", Some(9_000_000), 0),
                entry(reference(19, 4), ROOT, "big.bin", Some(77), flags::OFFLINE),
            ]
        );
        assert_eq!((parser.entries, parser.skipped), (5, 0));
    }

    /// The longer layout of NTFS 3.x with a security id.
    fn standard_3x(security: u32) -> Vec<u8> {
        let mut v = vec![0; 72];
        put(&mut v, 8, &MTIME.to_le_bytes());
        put(&mut v, 0x34, &security.to_le_bytes());
        resident(ATTR_STANDARD_INFORMATION, &v)
    }

    #[test]
    fn folders_carry_their_security_id() {
        let folder = |parent, n: &str, standard| record(1, 3, 0, &[standard, file_name(parent, 3, n)]);
        let records = [
            // 16 lies in 17: a child before its parent
            folder(reference(17, 1), "child", standard_3x(0x101)),
            folder(ROOT, "parent", standard_3x(0x102)),
            folder(ROOT, "old layout", standard(0)),
            record(1, 1, 0, &[standard_3x(0x103), file_name(ROOT, 3, "file")]),
            // 20: spread over several records
            record(
                1,
                3,
                0,
                &[standard_3x(0x104), resident(ATTR_ATTRIBUTE_LIST, &[0; 8]), file_name(ROOT, 3, "split")],
            ),
            record(1, 1, reference(20, 1), &[resident(ATTR_REPARSE_POINT, &[0; 4])]),
        ];
        let mut parser = Parser { record: 16, ..Default::default() };
        let mut got = Collect::default();
        for mut r in records {
            parser.record(&mut r, &mut got);
        }
        parser.finish(&mut got);
        let names: Vec<_> = got.0.iter().map(|e| String::from_utf16_lossy(&e.name)).collect();
        assert_eq!(names, ["child", "parent", "old layout", "file", "split"]);
        assert_eq!(got.1, [0x101, 0x102, 0, 0, 0x104]);
    }

    struct Image(Vec<u8>);
    impl ReadAt for Image {
        fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<()> {
            let at = offset as usize;
            let src = self.0.get(at..at + buf.len()).ok_or(io::ErrorKind::UnexpectedEof)?;
            buf.copy_from_slice(src);
            Ok(())
        }
    }

    /// 512 byte clusters, so records span two. The MFT is in two pieces, the second described by
    /// extension record 1 through an attribute list, and a record straddles the two pieces.
    fn fragmented_volume() -> (Image, Geometry) {
        let g = Geometry { cluster: 512, record: 1024, mft_lcn: 8, mft_bytes: 20 * 1024 };
        let mut list = vec![0; 64];
        for (i, (vcn, number)) in [(0u64, 0u64), (35, 1)].into_iter().enumerate() {
            let e = &mut list[i * 32..];
            put(e, 0, &ATTR_DATA.to_le_bytes());
            put(e, 4, &32u16.to_le_bytes());
            put(e, 8, &vcn.to_le_bytes());
            put(e, 16, &number.to_le_bytes());
        }
        let mut mft = vec![0; 20 * 1024];
        // clusters 8..43, then 100..105
        let zero = record(
            1,
            1,
            0,
            &[resident(ATTR_ATTRIBUTE_LIST, &list), nonresident(ATTR_DATA, 0, 20 * 1024, &[0x11, 35, 8])],
        );
        put(&mut mft, 0, &zero);
        let one = record(1, 1, reference(0, 1), &[nonresident(ATTR_DATA, 35, 0, &[0x11, 5, 100])]);
        put(&mut mft, 1024, &one);
        for (number, n) in [(16u64, "early"), (17, "straddles"), (19, "late")] {
            let r = record(1, 1, 0, &[standard(0), file_name(ROOT, 3, n)]);
            put(&mut mft, number as usize * 1024, &r);
        }
        let mut image = vec![0; 128 * 512];
        put(&mut image, 8 * 512, &mft[..35 * 512]);
        put(&mut image, 100 * 512, &mft[35 * 512..]);
        (Image(image), g)
    }

    #[test]
    fn scans_a_fragmented_mft() {
        let (image, g) = fragmented_volume();
        let mut got = Collect::default();
        let cursor = Some(Cursor { journal_id: 1, next: 2 });
        let outcome = scan_volume(&image, g, &mut got, &|_| {}, &CancelToken::never(), cursor).unwrap();
        assert_eq!(outcome, ScanOutcome { cursor, complete: true, skipped: 0 });
        let names: Vec<_> = got.0.iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, [name("early"), name("straddles"), name("late")]);

        let source = search_core::cancel::CancelSource::default();
        let old = source.next();
        source.next();
        let outcome = scan_volume(&image, g, &mut got, &|_| {}, &old, cursor).unwrap();
        assert!(!outcome.complete);
    }

    #[test]
    fn geometry_rejects_nonsense() {
        let mut d = vec![0; 96];
        put(&mut d, 40, &512u32.to_le_bytes());
        put(&mut d, 44, &4096u32.to_le_bytes());
        put(&mut d, 48, &1024u32.to_le_bytes());
        put(&mut d, 56, &4096u64.to_le_bytes());
        assert!(geometry(&d).is_some());
        put(&mut d, 44, &0u32.to_le_bytes());
        assert!(geometry(&d).is_none());
        assert!(geometry(&[]).is_none());
    }

    #[test]
    fn mutated_records_and_volumes_never_panic() {
        let seed = record(
            2,
            1,
            0,
            &[
                standard(0x400),
                file_name(ROOT, 1, "a name"),
                resident(ATTR_ATTRIBUTE_LIST, &[0; 40]),
                nonresident(ATTR_DATA, 0, 9, &[0x21, 2, 0, 1, 0x11, 3, 0xF0]),
                resident(ATTR_REPARSE_POINT, &[1, 2, 3, 4]),
            ],
        );
        let mut plain = seed.clone();
        assert!(fixup(&mut plain));
        let mut rng = XorShift(0x2545_F491_4F6C_DD1D);
        let mut parser = Parser { record: 16, ..Default::default() };
        let mut got = Collect::default();
        for _ in 0..150_000 {
            // on-disk bytes through the whole path
            parser.record(&mut rng.mutate(&seed), &mut got);
            // and past the update sequence check, straight into the attribute walker
            let bytes = rng.mutate(&plain);
            let mut node = Node::default();
            node.add(&bytes);
            node.emit(99, &mut got);
            attributes(&bytes).for_each(|a| {
                a.runs().and_then(decode_runs);
            });
            got.0.clear();
            got.1.clear();
        }
        parser.finish(&mut got);

        let (image, g) = fragmented_volume();
        for _ in 0..300 {
            let mut broken = Image(image.0.clone());
            let start = 8 * 512;
            let mut head = rng.mutate(&image.0[start..start + 2048]);
            head.resize(2048, 0);
            broken.0[start..start + 2048].copy_from_slice(&head);
            let _ = scan_volume(&broken, g, &mut got, &|_| {}, &CancelToken::never(), None);
        }
    }

    #[test]
    fn unelevated_scan_is_refused() {
        if super::super::is_elevated() {
            return;
        }
        let mut got = Collect::default();
        let error = scan_mft("C:", &mut got, &|_| {}, &CancelToken::never()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    #[ignore = "needs an elevated prompt: reads the MFT of C: and prints count and time"]
    fn real_mft_scan() {
        assert!(super::super::is_elevated(), "run from an elevated prompt");
        struct Count(u64);
        impl RecordSink for Count {
            fn push(&mut self, _: RawEntry<'_>, _: u32) {
                self.0 += 1;
            }
        }
        let mut count = Count(0);
        let start = std::time::Instant::now();
        let outcome = scan_mft("C:", &mut count, &|_| {}, &CancelToken::never()).unwrap();
        println!("{} entries in {:?}, {outcome:?}", count.0, start.elapsed());
        assert!(outcome.complete && count.0 > 10_000);
    }
}
