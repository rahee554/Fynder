//! A scan of a volume that already has an index. The entries are compared with it as they arrive and
//! only what differs is kept, so that checking a drive costs one bit per record and not a second
//! index.
//!
//! [`Compare`] is the sink of the scan. It only reads the state, which stays searchable. What it
//! found, a [`Diff`], is applied after a complete scan, in batches under short write locks. A scan
//! that is cut short is dropped and has changed nothing.
//!
//! The result is what a full build of the same entries would give. A record lives when the scan saw
//! it (or a change was put in its place) and its folders live as well; everything else goes.
use crate::base::{pack_size, pack_time, View, NONE};
use crate::builder::Collector;
use crate::provider::{EntrySink, RawEntry};
use crate::smart::{self, Census};
use crate::state::{Slot, State};
use parking_lot::RwLock;
use search_core::{flags, text};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Folders whose position is remembered. The entries of one folder may arrive in several runs, with
/// those of other folders in between.
const RUNS: usize = 256;

/// Where the comparison of one folder stands.
#[derive(Clone, Copy)]
struct Run {
    parent: u64,
    /// Original node number of the folder, or `NONE` when the index does not have it.
    node: u32,
    /// The base record that the next entry is expected to be, and the end of the folder.
    next: u32,
    end: u32,
    /// `CLOSED` and `PACKAGE` of the folder, as the index has it.
    bits: u8,
}

/// An entry that the index does not have as it is.
struct Pending {
    id: u64,
    parent: u64,
    name_end: u32,
    size: u32,
    modified: u32,
    flags: u8,
}

#[derive(Default)]
struct Bits(Vec<u64>);

impl Bits {
    fn get(&self, i: u32) -> bool {
        self.0.get(i as usize / 64).is_some_and(|w| w >> (i % 64) & 1 != 0)
    }
    /// True when the bit was not set before.
    fn set(&mut self, i: u32) -> bool {
        let (word, bit) = (i as usize / 64, 1u64 << (i % 64));
        if word >= self.0.len() {
            self.0.resize(word + 1, 0);
        }
        let new = self.0[word] & bit == 0;
        self.0[word] |= bit;
        new
    }
    fn ones(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().enumerate().flat_map(|(k, &word)| {
            let mut rest = word;
            std::iter::from_fn(move || {
                (rest != 0).then(|| {
                    let bit = rest.trailing_zeros();
                    rest &= rest - 1;
                    k as u32 * 64 + bit
                })
            })
        })
    }
}

/// Is `wide`, stored the way the index stores names, equal to `bytes`?
fn same_name(wide: &[u16], bytes: &[u8]) -> bool {
    if wide.len() == bytes.len() && wide.iter().zip(bytes).all(|(&w, &b)| w == u16::from(b) && b < 0x80) {
        return !bytes.contains(&0);
    }
    let mut rest = bytes;
    let mut buf = [0u8; 4];
    for c in char::decode_utf16(wide.iter().copied()) {
        let part: &[u8] = match c {
            Ok('\0') => b"?",
            Ok(c) => c.encode_utf8(&mut buf).as_bytes(),
            Err(e) => {
                let u = e.unpaired_surrogate();
                buf = [0xE0 | (u >> 12) as u8, 0x80 | ((u >> 6) & 0x3F) as u8, 0x80 | (u & 0x3F) as u8, 0];
                &buf[..3]
            }
        };
        match rest.strip_prefix(part) {
            Some(tail) => rest = tail,
            None => return false,
        }
    }
    rest.is_empty()
}

/// What a scan turned out to be.
pub(crate) enum Scanned {
    Diff(Diff),
    /// More differs than is worth keeping: all entries, for a full build.
    Full(Collector),
}

pub(crate) struct Compare<'a> {
    st: &'a State,
    v: View<'a>,
    runs: Box<[Run; RUNS]>,
    diff: Diff,
    /// Differences above which the comparison is given up.
    bound: usize,
    full: Option<Collector>,
    /// Folders below closed ones: what is in them is left out as well.
    inside: HashSet<u64>,
    /// Markers that were left out, for a full build.
    markers: Vec<(u64, u64, Vec<u16>)>,
}

/// Which records were seen as they are, and the entries that are different.
#[derive(Default)]
pub(crate) struct Diff {
    /// One bit per node.
    marked: Bits,
    seen: usize,
    pending: Vec<Pending>,
    names: Vec<u8>,
    /// Folders that the user can not list: nothing below them stays.
    unlisted: HashSet<u64>,
    /// What the files of each folder say, by folder id; only folders where they say something.
    census: HashMap<u64, Census>,
}

impl<'a> Compare<'a> {
    pub fn new(st: &'a State, bound: usize) -> Compare<'a> {
        let v = st.base.view();
        let root = st.info.root_id;
        // Each slot starts as the root's: only the slot of the root's own id is ever asked for it.
        let run = Run { parent: root, node: 0, next: 1, end: v.subtree(0).end as u32, bits: 0 };
        let mut diff = Diff::default();
        diff.marked.0 = vec![0; (st.n() as usize + st.slots.len()).div_ceil(64)];
        Compare {
            st,
            v,
            runs: Box::new([run; RUNS]),
            diff,
            bound,
            full: None,
            inside: HashSet::new(),
            markers: Vec::new(),
        }
    }

    pub fn finish(self) -> Scanned {
        match self.full {
            Some(c) => Scanned::Full(c),
            None => Scanned::Diff(self.diff),
        }
    }

    fn open(&self, parent: u64) -> Run {
        let node = if parent == self.st.info.root_id {
            Some(0)
        } else {
            // A walk lists a folder twice when it is moved meanwhile, and the index then has it
            // twice. Which of the two holds these entries is only known once the whole scan has
            // said which one is still there, so they are all kept for then.
            let v = &self.v;
            let mut folders = self.st.nodes_with(v, parent).filter(|&n| self.st.is_dir(v, n));
            match (folders.next(), folders.next()) {
                (Some(only), None) => Some(self.st.original(only)),
                _ => None,
            }
        };
        let bits = node.and_then(|n| self.st.current(n));
        let bits = bits.map_or(0, |n| self.st.meta(&self.v, n).flags & flags::ENGINE);
        match node {
            Some(node) if node < self.st.n() => {
                let end = self.v.subtree(node as usize).end as u32;
                Run { parent, node, next: node + 1, end, bits }
            }
            node => Run { parent, node: node.unwrap_or(NONE), next: 0, end: 0, bits },
        }
    }

    /// Takes note of what a file says about its folder. Returns its name for the index.
    fn note(&mut self, e: &RawEntry<'_>) -> Vec<u8> {
        let mut name = Vec::with_capacity(e.name.len());
        text::wide_to_wtf8(e.name, &mut name);
        let mut census = Census::default();
        census.add(&name);
        if !census.is_empty() {
            self.diff.census.entry(e.parent).or_default().add(&name);
        }
        name
    }

    #[inline]
    fn same_meta(&self, node: u32, size: u32, modified: u32, flags: u8) -> bool {
        let i = node as usize;
        if node < self.st.n() && self.st.patches.is_empty() {
            let v = &self.v;
            return v.size.get(i) == Some(&size)
                && v.modified.get(i) == Some(&modified)
                && v.flags.get(i).is_some_and(|f| f & !flags::ENGINE == flags);
        }
        let m = self.st.meta(&self.v, node);
        (m.size, m.modified, m.flags & !flags::ENGINE) == (size, modified, flags)
    }

    /// Too much differs: collect everything after all. What was seen as it is comes from the index,
    /// so the drive is not read twice.
    fn give_up(&mut self) {
        let (st, v, diff) = (self.st, self.v, std::mem::take(&mut self.diff));
        let mut all = Collector::default();
        for node in diff.marked.ones() {
            let Some(parent) = st.current(st.parent(&v, node)) else { continue };
            let (id, m) = (st.id(&v, node), st.meta(&v, node));
            let closed = m.flags & flags::DIR != 0 && diff.unlisted.contains(&id);
            let mark = if closed { flags::UNLISTED } else { 0 };
            // Whether it is closed or a package is for the build to say.
            let kind = m.flags & !flags::ENGINE | mark;
            all.push_packed(id, st.id(&v, parent), st.name(&v, node), m.size, m.modified, kind);
        }
        let mut from = 0;
        for p in &diff.pending {
            let name = &diff.names[from..p.name_end as usize];
            from = p.name_end as usize;
            all.push_packed(p.id, p.parent, name, p.size, p.modified, p.flags);
        }
        for (id, parent, name) in std::mem::take(&mut self.markers) {
            all.push(RawEntry { id, parent, name: &name, size: None, modified: None, flags: 0 });
        }
        self.full = Some(all);
    }
}

impl EntrySink for Compare<'_> {
    fn push(&mut self, e: RawEntry<'_>) {
        if let Some(full) = &mut self.full {
            return full.push(e);
        }
        if e.name.is_empty() {
            return;
        }
        if e.flags & flags::UNLISTED != 0 {
            self.diff.unlisted.insert(e.id);
        }
        let stored = e.flags & !(flags::UNLISTED | flags::ENGINE);
        let file = stored & flags::DIR == 0;
        let name = (self.st.rules.smart() && file).then(|| self.note(&e));
        let (size, modified) = (pack_size(e.size), pack_time(e.modified));
        let at = (e.parent.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as usize % RUNS;
        if self.runs[at].parent != e.parent {
            self.runs[at] = self.open(e.parent);
        }
        let Run { node: dir, mut next, end, bits, .. } = self.runs[at];
        // What a closed folder or a package does not take is not kept either, or every check of a
        // drive would find the same differences again.
        let closed = bits & flags::CLOSED != 0 || self.inside.contains(&e.parent);
        if closed {
            if !file {
                self.inside.insert(e.id);
            } else if name.as_deref().is_some_and(|n| smart::marker(n) & smart::OWN != 0)
                && self.markers.last().is_none_or(|m| m.1 != e.parent)
            {
                // What a full build needs to close the folder again; one such file says it.
                self.markers.push((e.id, e.parent, e.name.to_vec()));
            }
            return;
        }
        if name.as_deref().is_some_and(|n| self.st.rules.leaves_out(n, bits & flags::PACKAGE != 0)) {
            return;
        }
        if dir != NONE {
            let (st, v) = (self.st, self.v);
            let after = |i: u32| v.subtree(i as usize).end as u32;
            while next < end && st.is_dead(next) {
                next = after(next);
            }
            // The usual case: the folder lists its entries in the order the index has them.
            let i = next as usize;
            if next < end && v.id.get(i) == Some(&e.id) && same_name(e.name, v.name(i)) {
                self.runs[at].next = after(next);
                if self.same_meta(next, size, modified, stored) && self.diff.marked.set(next) {
                    self.diff.seen += 1;
                    return;
                }
            } else {
                let found = st.nodes_with(&v, e.id).find(|&n| {
                    !self.diff.marked.get(n)
                        && st.parent(&v, n) == dir
                        && self.same_meta(n, size, modified, stored)
                        && same_name(e.name, st.name(&v, n))
                });
                self.runs[at].next = next;
                if let Some(n) = found {
                    self.diff.marked.set(n);
                    self.diff.seen += 1;
                    if n > dir && n < end {
                        self.runs[at].next = after(n);
                    }
                    return;
                }
            }
        }
        let from = self.diff.names.len();
        text::wide_to_wtf8(e.name, &mut self.diff.names);
        self.diff.names[from..].iter_mut().filter(|b| **b == 0).for_each(|b| *b = b'?');
        self.diff.pending.push(Pending {
            id: e.id,
            parent: e.parent,
            name_end: self.diff.names.len() as u32,
            size,
            modified,
            flags: e.flags,
        });
        if self.diff.pending.len() > self.bound || self.diff.names.len() >= NONE as usize / 2 {
            self.give_up();
        }
    }
}

/// Changes applied under one write lock, so that a search never waits long.
pub(crate) const APPLY_BATCH: usize = 2_000;

type Shared = RwLock<Option<Arc<State>>>;

/// Runs `f` on the state under the write lock, once for each batch of `items`.
fn in_batches<T>(state: &Shared, items: &[T], mut f: impl FnMut(&mut State, View<'_>, &T)) {
    for batch in items.chunks(APPLY_BATCH) {
        let mut guard = state.write();
        // The scan has let go of its copy of the pointer, so this is the only one.
        let Some(st) = guard.as_mut().and_then(Arc::get_mut) else { return };
        let base = st.base.clone();
        let v = base.view();
        batch.iter().for_each(|item| f(st, v, item));
    }
}

impl Diff {
    fn name(&self, i: usize) -> &[u8] {
        let from = if i == 0 { 0 } else { self.pending[i - 1].name_end as usize };
        &self.names[from..self.pending[i].name_end as usize]
    }

    /// Makes the state what a full build of the scanned entries would be. The caller is the only
    /// writer. True when anything changed. `reopened`: folders that are closed no more; the scan may
    /// have left out what is in them, so the caller lists them.
    pub fn apply(mut self, state: &Shared, reopened: &mut Vec<u32>) -> bool {
        let Some((live, order)) = state.read().as_ref().map(|st| (st.live(), self.order(st))) else {
            return false;
        };
        let mut changed = false;
        let all_seen = self.pending.is_empty() && self.unlisted.is_empty() && self.seen == live;
        if !all_seen {
            in_batches(state, &order, |st, v, &i| changed |= self.place(st, &v, i as usize));
            changed |= self.sweep(state);
        }
        changed |= self.settle(state, reopened);
        // Folders that were renamed or moved, now or earlier, may rank what is in them differently,
        // or put it under an excluded path.
        let fixes = state.read().as_ref().map_or_else(Vec::new, |st| rebias(st));
        let excluded = fixes.iter().any(|f| f.1.is_none());
        changed |= !fixes.is_empty();
        in_batches(state, &fixes, |st, _, &(node, bias)| match bias {
            Some(b) => st.set_bias(node, b),
            None => st.remove(node),
        });
        if excluded {
            self.sweep(state);
        }
        changed
    }

    /// Closes folders and marks packages as a full build of the scanned entries would.
    fn settle(&self, state: &Shared, reopened: &mut Vec<u32>) -> bool {
        let (marks, gone) = state.read().as_ref().map_or_else(Default::default, |st| self.unsettled(st));
        in_batches(state, &marks, |st, v, &(node, bits)| {
            if st.meta(&v, node).flags & flags::CLOSED != 0 && bits & flags::CLOSED == 0 {
                reopened.push(st.original(node));
            }
            st.set_bits(&v, node, bits);
        });
        in_batches(state, &gone, |st, _, &node| st.remove(node));
        !marks.is_empty() || !gone.is_empty()
    }

    /// The folders whose bits are wrong, with the right ones, and the records that are in a closed
    /// folder or are run-time files of a package.
    fn unsettled(&self, st: &State) -> (Vec<(u32, u8)>, Vec<u32>) {
        const KNOWN: u8 = 1;
        /// Below a closed folder.
        const HIDDEN: u8 = 2;
        let (mut marks, mut gone) = (Vec::new(), Vec::new());
        if !st.rules.smart() {
            return (marks, gone);
        }
        let v = st.base.view();
        let n = st.n();
        // Per folder: what it should have, with `KNOWN`.
        let mut known = vec![0u8; n as usize + st.slots.len()];
        let none = Census::default();
        let census = |node: u32| self.census.get(&st.id(&v, node)).unwrap_or(&none);
        let mut path = Vec::new();
        for node in st.live_nodes() {
            // Up to a folder that is known, then down again.
            let mut at = if st.is_dir(&v, node) { Some(node) } else { st.current(st.parent(&v, node)) };
            while let Some(folder) = at.filter(|&f| f != 0 && known[f as usize] == 0) {
                if path.len() > 512 {
                    break;
                }
                path.push(folder);
                at = st.current(st.parent(&v, folder));
            }
            while let Some(folder) = path.pop() {
                let up = st.current(st.parent(&v, folder)).unwrap_or(0);
                let above = if up == 0 { 0 } else { known[up as usize] };
                if above & (HIDDEN | flags::CLOSED) != 0 {
                    known[folder as usize] = KNOWN | HIDDEN;
                    continue;
                }
                let own = census(folder);
                let id = st.id(&v, folder);
                let own = if self.unlisted.contains(&id) { &none } else { own };
                let name = st.folded(&v, folder);
                let beside = if smart::sibling_evidence(name) == 0 { 0 } else { census(up).markers };
                let closed = st.rules.closes(name, beside, own.markers);
                let package = above & flags::PACKAGE != 0 || own.is_package();
                let mut bits = match (closed, package) {
                    (true, _) => flags::CLOSED,
                    (false, true) => flags::PACKAGE,
                    _ => 0,
                };
                if bits != 0 && st.rules.has_kept() {
                    let chain = st.chain(&v, folder).unwrap_or_default();
                    let comps: Vec<_> = chain.iter().rev().map(|&c| st.folded(&v, c).to_vec()).collect();
                    if st.rules.keeps(&comps) {
                        bits = 0;
                    }
                }
                known[folder as usize] = KNOWN | bits;
                if st.meta(&v, folder).flags & flags::ENGINE != bits {
                    marks.push((folder, bits));
                }
            }
            let Some(up) = st.current(st.parent(&v, node)).filter(|&up| up != 0) else { continue };
            let above = known[up as usize];
            let runtime = above & flags::PACKAGE != 0
                && !st.is_dir(&v, node)
                && smart::is_runtime_file(st.folded(&v, node));
            if above & (HIDDEN | flags::CLOSED) != 0 || runtime {
                gone.push(node);
            }
        }
        (marks, gone)
    }

    /// The pending entries in the order to apply them: folders first, each after all folders above
    /// it, as the tree will be. So no move can make a loop on the way.
    fn order(&self, st: &State) -> Vec<u32> {
        let v = st.base.view();
        let is_dir = |i: usize| self.pending[i].flags & flags::DIR != 0;
        let dirs: HashMap<u64, u64> = (0..self.pending.len())
            .filter(|&i| is_dir(i))
            .map(|i| (self.pending[i].id, self.pending[i].parent))
            .collect();
        let above = |id: u64| {
            dirs.get(&id).copied().or_else(|| {
                // Of two folders with one id, the one that the scan saw.
                let mut folders = st.nodes_with(&v, id).filter(|&n| st.is_dir(&v, n));
                let first = folders.next()?;
                let node = std::iter::once(first).chain(folders).find(|&n| self.marked.get(n));
                let parent = st.current(st.parent(&v, node.unwrap_or(first)))?;
                Some(st.id(&v, parent))
            })
        };
        let depth = |i: u32| {
            let mut at = self.pending[i as usize].parent;
            let mut steps = 0u32;
            while at != st.info.root_id && steps < 512 {
                let Some(up) = above(at) else { break };
                (at, steps) = (up, steps + 1);
            }
            steps
        };
        let mut order: Vec<u32> = (0..self.pending.len() as u32).filter(|&i| is_dir(i as usize)).collect();
        order.sort_by_cached_key(|&i| depth(i));
        order.extend((0..self.pending.len() as u32).filter(|&i| !is_dir(i as usize)));
        order
    }

    /// Puts one pending entry into the index, in place of the record of the same file that fits
    /// best. Entries that a full build would drop are dropped.
    fn place(&mut self, st: &mut State, v: &View, i: usize) -> bool {
        let Pending { id, parent, size, modified, flags: raw, .. } = self.pending[i];
        if self.unlisted.contains(&parent) {
            return false;
        }
        let parent = if parent == st.info.root_id {
            0
        } else {
            let folder = st.nodes_with(v, parent).find(|&n| self.marked.get(n) && st.is_dir(v, n));
            match folder {
                Some(n) => st.original(n),
                None => return false, // an orphan, or in an excluded folder
            }
        };
        let name = self.name(i);
        let mut folded = Vec::with_capacity(name.len());
        text::fold_wtf8(name, &mut folded);
        let is_dir = raw & flags::DIR != 0;
        let fit = |n: u32| {
            let near = st.parent(v, n) == parent;
            2 * u8::from(near && st.name(v, n) == name)
                + u8::from(near && st.folded(v, n) == folded.as_slice())
                + u8::from(near)
        };
        let old = st
            .nodes_with(v, id)
            .filter(|&n| n != 0 && !self.marked.get(n) && st.is_dir(v, n) == is_dir)
            .max_by_key(|&n| fit(n));
        let meta = (size, modified, raw & !(flags::UNLISTED | flags::ENGINE));
        // Entries of a folder that the index has twice come here although nothing differs.
        if let Some(node) = old.filter(|&n| st.parent(v, n) == parent && st.name(v, n) == name) {
            let m = st.meta(v, node);
            if (m.size, m.modified, m.flags & !flags::ENGINE) == meta {
                self.marked.set(node);
                return false;
            }
        }
        let slot = Slot::new(id, parent, name, &folded, meta, 0);
        let Some(node) = st.place(v, old, slot) else { return false };
        self.marked.set(node);
        true
    }

    /// Removes every record that was not seen or is no longer below a folder that was.
    fn sweep(&self, state: &Shared) -> bool {
        let gone = state.read().as_ref().map_or_else(Vec::new, |st| self.gone(st));
        in_batches(state, &gone, |st, _, &node| st.remove(node));
        !gone.is_empty()
    }

    fn gone(&self, st: &State) -> Vec<u32> {
        const YES: u8 = 1;
        const NO: u8 = 2;
        const OPEN: u8 = 3;
        let v = st.base.view();
        let n = st.n();
        let mut known = vec![0u8; n as usize + st.slots.len()];
        let mut path = Vec::new();
        let mut gone = Vec::new();
        for node in st.live_nodes() {
            let mut at = node;
            let verdict = loop {
                match known[at as usize] {
                    0 => {}
                    OPEN => break NO, // a loop of folders, cut off from the root
                    verdict => break verdict,
                }
                path.push(at);
                if !self.marked.get(at) {
                    break NO;
                }
                known[at as usize] = OPEN;
                let parent = st.parent(&v, at);
                if parent == 0 {
                    break YES;
                }
                match st.current(parent) {
                    Some(up)
                        if st.is_dir(&v, up)
                            && (self.unlisted.is_empty() || !self.unlisted.contains(&st.id(&v, up))) =>
                    {
                        at = up
                    }
                    _ => break NO,
                }
            };
            path.drain(..).for_each(|p| known[p as usize] = verdict);
            if known[node as usize] == NO {
                gone.push(node);
            }
        }
        gone
    }
}

/// Records below renamed or moved folders whose bias is not what a full build gives, with the right
/// one; `None` for those that are now excluded.
fn rebias(st: &State) -> Vec<(u32, Option<i8>)> {
    let mut roots = st.moved_folders();
    if roots.is_empty() {
        return Vec::new();
    }
    let v = st.base.view();
    let n = st.n();
    let mut slots: HashMap<u32, Vec<u32>> = HashMap::new();
    for (k, s) in st.slots.iter().enumerate().filter(|(_, s)| s.alive) {
        slots.entry(s.parent).or_default().push(n + k as u32);
    }
    // Upper folders first, so that the lower ones start from the corrected bias.
    roots.sort_by_cached_key(|&r| st.current(r).and_then(|c| st.chain(&v, c)).map_or(0, |c| c.len()));
    // With rules for paths, a name further down may newly match one.
    let deep = !st.rules.paths().is_empty();
    let mut new: HashMap<u32, Option<i8>> = HashMap::new();
    let mut stack = Vec::new();
    for root in roots {
        let Some(node) = st.current(root) else { continue };
        let parent = st.parent(&v, node);
        let Some(up) = st.current(parent) else { continue };
        let inherited = new.get(&up).copied().flatten().unwrap_or_else(|| st.bias(&v, up));
        let bias = st.place_bias(&v, parent, inherited, st.folded(&v, node), true);
        if bias != Some(st.bias(&v, node)) {
            new.insert(node, bias);
        }
        let Some(bias) = bias else { continue };
        stack.push((st.original(node), bias));
        while let Some((dir, above)) = stack.pop() {
            let base = if dir < n { v.subtree(dir as usize) } else { 0..0 };
            let mut i = base.start as u32 + 1;
            let below = std::iter::from_fn(|| {
                while (i as usize) < base.end {
                    let child = i;
                    i = v.subtree(child as usize).end as u32;
                    if !st.is_dead(child) {
                        return Some(child);
                    }
                }
                None
            });
            for child in below.chain(slots.get(&dir).into_iter().flatten().copied()) {
                let is_dir = st.is_dir(&v, child);
                let bias = st.place_bias(&v, dir, above, st.folded(&v, child), is_dir);
                let differs = bias != Some(st.bias(&v, child));
                if differs {
                    new.insert(child, bias);
                } else {
                    new.remove(&child);
                }
                if let Some(bias) = bias.filter(|_| is_dir && (differs || deep)) {
                    stack.push((st.original(child), bias));
                }
            }
        }
    }
    new.into_iter().collect()
}
