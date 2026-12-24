//! Files of one volume: `<key>-<seq>.idx` (snapshot) and `<key>-<seq>.delta` (changes since).
//!
//! The delta file spares a rescan when the change journal has moved on too far between two runs. It
//! is optional: losing it only means that more of the journal is replayed.
use crate::base::{checksum, Base};
use crate::provider::{Change, Cursor, OwnedEntry};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"FYNDDLT1";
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

    /// The newest usable snapshot; everything else of this volume is removed. The second value is
    /// the sequence number for the next snapshot.
    pub fn load(&self) -> (Option<(Base, u32)>, u32) {
        let all = self.sequences();
        let next = all.first().map_or(1, |s| s.wrapping_add(1).max(1));
        let mut found = None;
        for seq in all {
            if found.is_none() {
                match Base::open(&self.snapshot_path(seq)) {
                    Ok(b) if b.meta.key == self.key => {
                        found = Some((b, seq));
                        continue;
                    }
                    _ => {}
                }
            }
            self.remove(seq);
        }
        (found, next)
    }

    pub fn remove(&self, seq: u32) {
        let _ = std::fs::remove_file(self.snapshot_path(seq));
        self.remove_delta(seq);
    }

    pub fn remove_delta(&self, seq: u32) {
        let _ = std::fs::remove_file(self.delta_path(seq));
    }

    pub fn save_delta(&self, seq: u32, cursor: Cursor, changes: &[Change]) -> io::Result<()> {
        let bytes = encode(cursor, changes);
        let path = self.delta_path(seq);
        let temp = path.with_extension("tmp");
        let mut f = std::fs::File::create(&temp)?;
        f.write_all(&bytes)?;
        f.sync_data()?;
        drop(f);
        std::fs::rename(&temp, &path)
    }

    pub fn load_delta(&self, seq: u32) -> Option<(Cursor, Vec<Change>)> {
        let path = self.delta_path(seq);
        if std::fs::metadata(&path).ok()?.len() > MAX_DELTA_FILE {
            return None;
        }
        decode(&std::fs::read(path).ok()?)
    }
}

fn encode(cursor: Cursor, changes: &[Change]) -> Vec<u8> {
    let mut b = Vec::with_capacity(64 + changes.len() * 64);
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&cursor.journal_id.to_le_bytes());
    b.extend_from_slice(&cursor.next.to_le_bytes());
    let mut count = 0u32;
    b.extend_from_slice(&[0; 4]);
    for c in changes {
        match c {
            Change::Upsert(e) => {
                b.push(1);
                b.extend_from_slice(&e.id.to_le_bytes());
                b.extend_from_slice(&e.parent.to_le_bytes());
                b.extend_from_slice(&e.size.unwrap_or(u64::MAX).to_le_bytes());
                b.extend_from_slice(&e.modified.unwrap_or(i64::MIN).to_le_bytes());
                b.push(e.flags);
                let len = e.name.len().min(u16::MAX as usize);
                b.extend_from_slice(&(len as u16).to_le_bytes());
                b.extend(e.name[..len].iter().flat_map(|u| u.to_le_bytes()));
            }
            Change::Delete(id) => {
                b.push(2);
                b.extend_from_slice(&id.to_le_bytes());
            }
            // Never produced by `State::delta_changes`.
            Change::UpsertPath { .. } | Change::DeletePath { .. } | Change::Listing { .. } => continue,
        }
        count += 1;
    }
    b[24..28].copy_from_slice(&count.to_le_bytes());
    let sum = checksum(1, &b);
    b.extend_from_slice(&sum.to_le_bytes());
    b
}

struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, tail) = self.0.split_first_chunk::<N>()?;
        self.0 = tail;
        Some(*head)
    }
    fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }
}

fn decode(bytes: &[u8]) -> Option<(Cursor, Vec<Change>)> {
    let (body, sum) = bytes.split_last_chunk::<8>()?;
    if checksum(1, body) != u64::from_le_bytes(*sum) {
        return None;
    }
    let mut r = Reader(body.strip_prefix(MAGIC)?);
    let cursor = Cursor { journal_id: r.u64()?, next: r.u64()? as i64 };
    let count = u32::from_le_bytes(r.take()?);
    let mut out = Vec::with_capacity((count as usize).min(body.len() / 9));
    for _ in 0..count {
        out.push(match r.take::<1>()? {
            [1] => {
                let (id, parent, size, modified) = (r.u64()?, r.u64()?, r.u64()?, r.u64()? as i64);
                let [flags] = r.take()?;
                let len = u16::from_le_bytes(r.take()?) as usize;
                let mut name = Vec::with_capacity(len);
                for _ in 0..len {
                    name.push(u16::from_le_bytes(r.take()?));
                }
                Change::Upsert(OwnedEntry {
                    id,
                    parent,
                    name,
                    size: (size != u64::MAX).then_some(size),
                    modified: (modified != i64::MIN).then_some(modified),
                    flags,
                })
            }
            [2] => Change::Delete(r.u64()?),
            _ => return None,
        });
    }
    r.0.is_empty().then_some((cursor, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_round_trip_and_damage() {
        let e = OwnedEntry {
            id: 7,
            parent: 5,
            name: vec![0xD800, 0x41],
            size: None,
            modified: Some(-3),
            flags: 9,
        };
        let changes = vec![Change::Upsert(e), Change::Delete(3)];
        let cursor = Cursor { journal_id: 1, next: -2 };
        let bytes = encode(cursor, &changes);
        assert_eq!(decode(&bytes), Some((cursor, changes)));
        for i in 0..bytes.len() {
            let mut bad = bytes.clone();
            bad[i] ^= 0x40;
            assert_eq!(decode(&bad), None, "flip at {i}");
            assert_eq!(decode(&bytes[..i]), None, "cut at {i}");
        }
    }
}
