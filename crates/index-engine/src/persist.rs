//! Files of one volume: `<key>-<seq>.idx` (snapshot) and `<key>-<seq>.delta` (changes since).
//!
//! The delta file holds what a [`State`] has on top of its snapshot, record numbers and all, so that
//! the next start shows the last known state at once. It belongs to exactly one snapshot and is
//! optional: losing it only means that more of the journal is replayed, or more found by the scan.
use crate::base::{checksum, Base, NONE};
use crate::provider::Cursor;
use crate::state::{MetaPatch, Slot, State};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAGIC: &[u8; 8] = b"FYNDDLT2";
const MAX_DELTA_FILE: u64 = 256 << 20;

pub struct Store {
    dir: PathBuf,
    key: u64,
}

impl Store {
    pub fn new(dir: &Path, key: u64) -> io::Result<Store> {
        std::fs::create_dir_all(dir)?;
        Ok(Store { dir: dir.to_path_buf(), key })
    }

    pub fn snapshot_path(&self, seq: u32) -> PathBuf {
        self.dir.join(format!("{:016x}-{seq:08}.idx", self.key))
    }
    fn delta_path(&self, seq: u32) -> PathBuf {
        self.dir.join(format!("{:016x}-{seq:08}.delta", self.key))
    }

    /// Sequence numbers with a snapshot file, newest first.
    fn sequences(&self) -> Vec<u32> {
        let prefix = format!("{:016x}-", self.key);
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut out: Vec<u32> = entries
            .filter_map(|e| {
                let name = e.ok()?.file_name().into_string().ok()?;
                name.strip_prefix(&prefix)?.strip_suffix(".idx")?.parse().ok()
            })
            .collect();
        out.sort_unstable_by(|a, b| b.cmp(a));
        out
    }

    /// The newest usable snapshot; everything else of this volume is removed, except a file that
    /// can not be read just now. The second value is the sequence number for the next snapshot.
    pub fn load(&self) -> (Option<(Base, u32)>, u32) {
        let all = self.sequences();
        let next = all.first().map_or(1, |s| s.wrapping_add(1).max(1));
        let mut found = None;
        for seq in all {
            if found.is_none() {
                match open(&self.snapshot_path(seq)) {
                    Ok(b) if b.meta.key == self.key => {
                        found = Some((b, seq));
                        continue;
                    }
                    Ok(_) => {}
                    // The content is wrong.
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => {}
                    // Says nothing about the content: a later start may well read it.
                    Err(_) => continue,
                }
            }
            self.remove(seq);
        }
        (found, next)
    }

    /// Removes every file of this volume.
    pub fn remove_all(&self) {
        self.sequences().into_iter().for_each(|seq| self.remove(seq));
    }

    pub fn remove(&self, seq: u32) {
        let _ = std::fs::remove_file(self.snapshot_path(seq));
        self.remove_delta(seq);
    }

    pub fn remove_delta(&self, seq: u32) {
        let _ = std::fs::remove_file(self.delta_path(seq));
    }

    pub fn save_delta(&self, seq: u32, cursor: Option<Cursor>, state: &State) -> io::Result<()> {
        let bytes = encode(cursor, state);
        let path = self.delta_path(seq);
        let temp = path.with_extension("tmp");
        let mut f = std::fs::File::create(&temp)?;
        f.write_all(&bytes)?;
        f.sync_data()?;
        drop(f);
        std::fs::rename(&temp, &path)
    }

    /// Applies the saved changes to `state`, which holds nothing but the snapshot yet, and returns
    /// the position they reach. `None`, with `state` untouched, when there are none for it.
    pub fn load_delta(&self, seq: u32, state: &mut State) -> Option<Option<Cursor>> {
        let path = self.delta_path(seq);
        if std::fs::metadata(&path).ok()?.len() > MAX_DELTA_FILE {
            return None;
        }
        decode(&std::fs::read(path).ok()?, state)
    }
}

/// Opens a snapshot; another program may be holding it for a moment.
fn open(path: &Path) -> io::Result<Base> {
    let mut tries = 1;
    loop {
        match Base::open(path) {
            Err(e) if e.kind() != io::ErrorKind::InvalidData && tries < 4 => {
                std::thread::sleep(Duration::from_millis(100 * tries));
                tries += 1;
            }
            result => return result,
        }
    }
}

fn encode(cursor: Option<Cursor>, st: &State) -> Vec<u8> {
    let mut b = Vec::with_capacity(64 + st.slots.len() * 80 + st.patches.len() * 14);
    let u32_to = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    let u64_to = |b: &mut Vec<u8>, v: u64| b.extend_from_slice(&v.to_le_bytes());
    b.extend_from_slice(MAGIC);
    u64_to(&mut b, st.base.identity());
    b.push(u8::from(cursor.is_some()));
    let cursor = cursor.unwrap_or_default();
    u64_to(&mut b, cursor.journal_id);
    u64_to(&mut b, cursor.next as u64);
    let dead = st.dead.iter().enumerate().filter(|(_, &w)| w != 0);
    u32_to(&mut b, dead.clone().count() as u32);
    for (at, &word) in dead {
        u32_to(&mut b, at as u32);
        u64_to(&mut b, word);
    }
    // Dead slots too: children refer to slots by their place.
    u32_to(&mut b, st.slots.len() as u32);
    for s in &st.slots {
        u64_to(&mut b, s.id);
        for v in [s.parent, s.base, s.size, s.modified] {
            u32_to(&mut b, v);
        }
        b.extend_from_slice(&[s.flags, s.bias as u8, u8::from(s.alive)]);
        u32_to(&mut b, s.name().len() as u32);
        b.extend_from_slice(s.name());
        b.extend_from_slice(s.folded());
    }
    u32_to(&mut b, st.patches.len() as u32);
    for (&record, p) in &st.patches {
        for v in [record, p.size, p.modified] {
            u32_to(&mut b, v);
        }
        b.extend_from_slice(&[p.flags, p.bias as u8]);
    }
    u32_to(&mut b, st.moved_dirs.len() as u32);
    st.moved_dirs.iter().for_each(|&d| u32_to(&mut b, d));
    let sum = checksum(1, &b);
    u64_to(&mut b, sum);
    b
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, tail) = self.0.split_first_chunk::<N>()?;
        self.0 = tail;
        Some(*head)
    }
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        Some(head)
    }
    fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }
    /// A count of items of at least `size` bytes each, so that damage can not ask for much memory.
    fn count(&mut self, size: usize) -> Option<usize> {
        let n = self.u32()? as usize;
        (n <= self.0.len() / size).then_some(n)
    }
}

fn decode(bytes: &[u8], st: &mut State) -> Option<Option<Cursor>> {
    let (body, sum) = bytes.split_last_chunk::<8>()?;
    if checksum(1, body) != u64::from_le_bytes(*sum) {
        return None;
    }
    let mut r = Reader(body.strip_prefix(MAGIC)?);
    if r.u64()? != st.base.identity() {
        return None;
    }
    let [has_cursor] = r.take()?;
    let cursor = Cursor { journal_id: r.u64()?, next: r.u64()? as i64 };
    let records = st.n();
    let mut dead = vec![0u64; st.dead.len()];
    for _ in 0..r.count(12)? {
        let at = r.u32()? as usize;
        *dead.get_mut(at)? = r.u64()?;
    }
    // The root never dies, and there is nothing past the last record.
    let root = dead.first().is_some_and(|w| w & 1 != 0);
    let past = !records.is_multiple_of(64) && dead.last().is_some_and(|w| w >> (records % 64) != 0);
    if root || past {
        return None;
    }
    let count = r.count(31)?;
    let nodes = (records as usize).checked_add(count).filter(|&n| n < NONE as usize)?;
    let mut slots = Vec::with_capacity(count);
    for _ in 0..count {
        let id = r.u64()?;
        let (parent, base, size, modified) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        let [flags, bias, alive] = r.take()?;
        let len = r.u32()? as usize;
        let (name, folded) = (r.bytes(len)?, r.bytes(len)?);
        if parent as usize >= nodes || (base != NONE && base >= records) {
            return None;
        }
        let mut slot = Slot::new(id, parent, name, folded, (size, modified, flags), bias as i8);
        (slot.base, slot.alive) = (base, alive != 0);
        slots.push(slot);
    }
    let count = r.count(14)?;
    let mut patches = HashMap::with_capacity(count);
    for _ in 0..count {
        let (record, size, modified) = (r.u32()?, r.u32()?, r.u32()?);
        let [flags, bias] = r.take()?;
        if record >= records {
            return None;
        }
        patches.insert(record, MetaPatch { size, modified, flags, bias: bias as i8 });
    }
    let mut moved = Vec::new();
    for _ in 0..r.count(4)? {
        moved.push(r.u32().filter(|&d| d < records)?);
    }
    if !r.0.is_empty() {
        return None;
    }

    st.dead_count = dead.iter().map(|w| w.count_ones() as usize).sum();
    st.dead = dead;
    for (k, s) in slots.iter_mut().enumerate() {
        if s.alive {
            st.live_slots += 1;
            *st.slot_children.entry(s.parent).or_default() += 1;
        }
        if s.base == NONE {
            s.next_same_id = st.slot_by_id.insert(s.id, k as u32).unwrap_or(NONE);
        } else {
            st.overrides.insert(s.base, k as u32);
        }
    }
    (st.slots, st.patches) = (slots, patches);
    st.moved_dirs.extend(moved);
    Some((has_cursor != 0).then_some(cursor))
}
