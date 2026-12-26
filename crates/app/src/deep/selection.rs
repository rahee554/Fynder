//! Which rows of the table are selected. A bit per row, so that "select all" costs nothing per result,
//! and the rows that must stay selected when the list is made again.
use search_core::{RecordRef, StableId};
use std::collections::HashMap;

#[derive(Default)]
pub struct Selection {
    bits: Vec<u64>,
    len: usize,
    count: usize,
    anchor: usize,
}

impl Selection {
    /// Nothing selected, for a list of `len` rows.
    pub fn reset(&mut self, len: usize) {
        self.bits.clear();
        self.bits.resize(len.div_ceil(64), 0);
        (self.len, self.count, self.anchor) = (len, 0, 0);
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn is_all(&self) -> bool {
        self.len > 0 && self.count == self.len
    }

    pub fn anchor(&self) -> usize {
        self.anchor
    }

    pub fn set_anchor(&mut self, row: usize) {
        self.anchor = row.min(self.len.saturating_sub(1));
    }

    pub fn contains(&self, row: usize) -> bool {
        self.bits.get(row / 64).is_some_and(|w| w & (1 << (row % 64)) != 0)
    }

    pub fn set(&mut self, row: usize, on: bool) {
        if row >= self.len || self.contains(row) == on {
            return;
        }
        self.bits[row / 64] ^= 1 << (row % 64);
        self.count = if on { self.count + 1 } else { self.count - 1 };
    }

    pub fn all(&mut self) {
        self.bits.fill(u64::MAX);
        if let (Some(last), rest @ 1..) = (self.bits.last_mut(), self.len % 64) {
            *last = (1 << rest) - 1;
        }
        self.count = self.len;
    }

    pub fn clear(&mut self) {
        self.bits.fill(0);
        self.count = 0;
    }

    /// A click or arrow key. `ctrl` toggles, `shift` takes everything from the anchor.
    pub fn click(&mut self, row: usize, ctrl: bool, shift: bool) {
        if row >= self.len {
            return;
        }
        if !ctrl {
            self.clear();
        }
        if shift {
            let (from, to) = (self.anchor.min(row), self.anchor.max(row));
            for i in from..=to {
                self.set(i, true);
            }
        } else {
            let on = !ctrl || !self.contains(row);
            self.set(row, on);
            self.anchor = row;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.bits.iter().enumerate().flat_map(|(n, &word)| {
            let mut rest = word;
            std::iter::from_fn(move || {
                let bit = (rest != 0).then(|| rest.trailing_zeros() as usize)?;
                rest &= rest - 1;
                Some(n * 64 + bit)
            })
        })
    }
}

/// A row as it is remembered across a new result list.
pub type Mark = (RecordRef, StableId);

/// Where the remembered rows are now. Matches the record first (cheap) and confirms it by id; what
/// is left is looked for by id among the first `deep` rows, which covers renames and rebuilds.
pub fn locate(
    records: impl Iterator<Item = RecordRef> + Clone,
    wanted: &[Mark],
    id_of: impl Fn(RecordRef) -> Option<StableId>,
    deep: usize,
) -> Vec<Option<usize>> {
    let mut found = vec![None; wanted.len()];
    let mut by_record: HashMap<RecordRef, Vec<usize>> = HashMap::new();
    for (i, mark) in wanted.iter().enumerate() {
        by_record.entry(mark.0).or_default().push(i);
    }
    let mut left = wanted.len();
    for (row, record) in records.clone().enumerate() {
        if left == 0 {
            return found;
        }
        let Some(marks) = by_record.get(&record) else { continue };
        let id = id_of(record);
        for &i in marks {
            if found[i].is_none() && id == Some(wanted[i].1) {
                found[i] = Some(row);
                left -= 1;
            }
        }
    }
    let mut by_id: HashMap<StableId, Vec<usize>> = HashMap::new();
    for (i, mark) in wanted.iter().enumerate().filter(|(i, _)| found[*i].is_none()) {
        by_id.entry(mark.1).or_default().push(i);
    }
    for (row, record) in records.take(deep).enumerate() {
        if by_id.is_empty() {
            break;
        }
        let Some(marks) = id_of(record).and_then(|id| by_id.remove(&id)) else { continue };
        for i in marks {
            found[i] = Some(row);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(s: &Selection) -> Vec<usize> {
        s.iter().collect()
    }

    #[test]
    fn click_toggle_and_range() {
        let mut s = Selection::default();
        s.reset(200);
        s.click(5, false, false);
        s.click(70, false, true);
        assert_eq!(s.count(), 66);
        assert_eq!((picked(&s)[0], picked(&s)[65], s.anchor()), (5, 70, 5));
        s.click(3, false, true);
        assert_eq!(picked(&s), [3, 4, 5]);
        s.click(4, true, false);
        s.click(9, true, false);
        assert_eq!(picked(&s), [3, 5, 9]);
        s.click(11, true, true);
        assert_eq!(picked(&s), [3, 5, 9, 10, 11]);
        s.click(1, false, false);
        assert_eq!(picked(&s), [1]);
        s.click(500, false, false);
        assert_eq!(picked(&s), [1]);
    }

    #[test]
    fn select_all_stops_at_the_end() {
        let mut s = Selection::default();
        for len in [0, 1, 64, 130] {
            s.reset(len);
            s.all();
            assert_eq!((s.count(), picked(&s).len()), (len, len));
            assert_eq!(s.is_all(), len > 0);
            assert!(!s.contains(len));
        }
        s.click(2, true, false);
        assert_eq!(s.count(), 129);
        assert!(!s.is_all());
    }

    #[test]
    fn rows_are_found_again() {
        let record = |index| RecordRef { generation: 1, slot: 0, index };
        let id = |file| StableId { volume: 1, file };
        // New list: 30 moved to the front, 20 was deleted and its record reused by 99, 10 has a
        // new record.
        let now = [(3, 30), (2, 99), (7, 10), (4, 40)];
        let records: Vec<_> = now.iter().map(|n| record(n.0)).collect();
        let id_of = |r: RecordRef| now.iter().find(|n| n.0 == r.index).map(|n| id(n.1));
        let wanted = [(record(1), id(10)), (record(2), id(20)), (record(3), id(30)), (record(3), id(30))];
        let found = locate(records.iter().copied(), &wanted, id_of, 100);
        assert_eq!(found, [Some(2), None, Some(0), Some(0)]);
        assert_eq!(locate(records.iter().copied(), &wanted[..1], id_of, 2), [None]);
    }
}
