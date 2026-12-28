//! Turns an unordered stream of entries into the pre-ordered columns of a snapshot and writes them.
//!
//! A drive has millions of records, so no column is held twice: the collector keeps its data in
//! chunks, each section of the file is made and written in pieces, and what no later section needs
//! is freed at once.
use crate::base::{pack_size, pack_time, Base, Meta, Sect, Writer, NONE};
use crate::provider::{EntrySink, RawEntry};
use crate::rules::{self, PathRule, Rules};
use crate::smart::{Census, Marks};
use rayon::prelude::*;
use search_core::{flags, matcher, text};
use std::collections::HashMap;
use std::io;
use std::path::Path;

/// Extension id for "too many different extensions"; such records are matched by name.
pub const EXT_OTHER: u16 = u16::MAX;
/// Extension id of names without one.
pub const EXT_NONE: u16 = 0;
const MAX_EXT_LEN: usize = 16;
/// Bytes in a full chunk of a collector column.
const CHUNK_BYTES: usize = 1 << 20;
/// Records that are gathered, converted and written together.
const PIECE: usize = 64 * 1024;

/// A folder that the pre-order walk is in.
struct Open {
    record: u32,
    next: u32,
    end: u32,
    /// Markers of the files directly in it.
    markers: Marks,
    package: bool,
}

/// Folded names, NUL separated, and the length and character mask of each.
type Folded = (Vec<u8>, Vec<(u32, u32)>);

/// A column that grows without moving what it holds, and with at most one chunk of slack. The first
/// chunk grows as a `Vec` does, so that a small volume stays small.
struct Chunks<T> {
    full: Vec<Vec<T>>,
}

impl<T> Default for Chunks<T> {
    fn default() -> Self {
        Chunks { full: Vec::new() }
    }
}

impl<T: Copy> Chunks<T> {
    const PER: usize = CHUNK_BYTES / size_of::<T>();

    fn push(&mut self, value: T) {
        match self.full.last_mut() {
            Some(c) if c.len() < Self::PER => c.push(value),
            Some(_) => {
                let mut c = Vec::with_capacity(Self::PER);
                c.push(value);
                self.full.push(c);
            }
            None => self.full.push(vec![value]),
        }
    }
    #[inline]
    fn get(&self, i: usize) -> T {
        self.full[i / Self::PER][i % Self::PER]
    }
    fn len(&self) -> usize {
        self.full.last().map_or(0, |c| (self.full.len() - 1) * Self::PER + c.len())
    }
    #[inline]
    fn set(&mut self, i: usize, value: T) {
        self.full[i / Self::PER][i % Self::PER] = value;
    }
}

/// Names one after the other; none of them crosses a chunk. A position is chunk and offset in one.
#[derive(Default)]
struct Arena {
    chunks: Vec<Vec<u8>>,
}

impl Arena {
    /// The chunk that takes the next name, of at most `room` bytes.
    fn tail(&mut self, room: usize) -> &mut Vec<u8> {
        if self.chunks.last().is_none_or(|c| c.len() + room > CHUNK_BYTES) {
            let c = if self.chunks.is_empty() { Vec::new() } else { Vec::with_capacity(CHUNK_BYTES) };
            self.chunks.push(c);
        }
        let last = self.chunks.len() - 1;
        &mut self.chunks[last]
    }
    fn end(&self) -> usize {
        self.chunks.last().map_or(0, |c| (self.chunks.len() - 1) * CHUNK_BYTES + c.len())
    }
    /// The name that ends at `end`, the one before it having ended at `before`.
    #[inline]
    fn get(&self, before: usize, end: usize) -> &[u8] {
        let chunk = (end - 1) / CHUNK_BYTES;
        let base = chunk * CHUNK_BYTES;
        &self.chunks[chunk][before.max(base) - base..end - base]
    }
}

/// Collects entries in arrival order.
#[derive(Default)]
pub struct Collector {
    id: Chunks<u64>,
    /// Entries come folder by folder, so the parent is kept once per run: the first entry of each
    /// run and the parent of it.
    run_start: Chunks<u32>,
    run_parent: Chunks<u64>,
    last_parent: u64,
    /// End of each name in `names`.
    name_end: Chunks<u32>,
    names: Arena,
    size: Chunks<u32>,
    modified: Chunks<u32>,
    flags: Chunks<u8>,
    /// Entries refused because a 32-bit limit was reached.
    pub dropped: u64,
}

impl EntrySink for Collector {
    fn push(&mut self, e: RawEntry<'_>) {
        if e.name.is_empty() || !self.fits() {
            return;
        }
        let names = self.names.tail(3 * e.name.len());
        let start = names.len();
        text::wide_to_wtf8(e.name, names);
        // NUL separates names in the snapshot.
        names[start..].iter_mut().filter(|b| **b == 0).for_each(|b| *b = b'?');
        self.add(e.id, e.parent, pack_size(e.size), pack_time(e.modified), e.flags & !flags::ENGINE);
    }
}

impl Collector {
    pub fn len(&self) -> usize {
        self.id.len()
    }

    /// Takes an entry that is in the form of the index already. Its `CLOSED` and `PACKAGE` bits are
    /// kept: what proved them may not be among the entries any more.
    pub fn push_packed(&mut self, id: u64, parent: u64, name: &[u8], size: u32, modified: u32, flags: u8) {
        if name.is_empty() || !self.fits() {
            return;
        }
        self.names.tail(name.len()).extend_from_slice(name);
        self.add(id, parent, size, modified, flags);
    }

    /// Room for the longest name, and for one NUL per record later on.
    fn fits(&mut self) -> bool {
        let full = self.names.end() + self.len() + 2 * CHUNK_BYTES >= NONE as usize
            || self.len() >= NONE as usize - 2;
        self.dropped += u64::from(full);
        !full
    }

    /// The rest of an entry whose name has just been added.
    fn add(&mut self, id: u64, parent: u64, size: u32, modified: u32, flags: u8) {
        if self.len() == 0 || parent != self.last_parent {
            self.run_start.push(self.len() as u32);
            self.run_parent.push(parent);
            self.last_parent = parent;
        }
        self.id.push(id);
        self.name_end.push(self.names.end() as u32);
        self.size.push(size);
        self.modified.push(modified);
        self.flags.push(flags);
    }

    fn name(&self, i: usize) -> &[u8] {
        let before = if i == 0 { 0 } else { self.name_end.get(i - 1) as usize };
        self.names.get(before, self.name_end.get(i) as usize)
    }

    /// The node of each entry's parent folder. Node numbers: 0 is the root, entry i is node i + 1.
    fn parent_nodes(&self, root_id: u64) -> Vec<u32> {
        let n = self.len();
        // Folders by id. A folder has exactly one name, so the first entry is the only one.
        let mut dirs: Vec<(u64, u32)> = (0..n)
            .into_par_iter()
            .filter(|&i| self.flags.get(i) & flags::DIR != 0)
            .map(|i| (self.id.get(i), i as u32))
            .collect();
        dirs.par_sort_unstable();
        let runs = self.run_start.len();
        let mut out = vec![NONE; n];
        out.par_chunks_mut(PIECE).enumerate().for_each(|(k, piece)| {
            let from = k * PIECE;
            // The last run that starts at or before the first entry of this piece.
            let (mut low, mut high) = (0, runs);
            while high - low > 1 {
                let mid = (low + high) / 2;
                if self.run_start.get(mid) as usize <= from {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            let mut at = 0;
            for run in low..runs {
                let next = if run + 1 < runs { self.run_start.get(run + 1) as usize } else { n };
                let parent = self.run_parent.get(run);
                let node = if parent == root_id {
                    0
                } else {
                    let found = dirs.partition_point(|d| d.0 < parent);
                    dirs.get(found).filter(|d| d.0 == parent).map_or(NONE, |d| d.1 + 1)
                };
                let end = (next - from).min(piece.len());
                piece[at..end].fill(node);
                at = end;
                if at == piece.len() {
                    break;
                }
            }
        });
        out
    }

    /// What the files directly in a folder say about it.
    fn census<'a>(&self, node: u32, kids: &impl Fn(u32) -> &'a [u32]) -> Census {
        let mut census = Census::default();
        for &k in kids(node) {
            let i = k as usize - 1;
            if self.flags.get(i) & flags::DIR == 0 {
                census.add(self.name(i));
            }
        }
        census
    }

    /// Is the folder `fold`, in the last folder of `stack`, one to leave as it is?
    fn kept(&self, rules: &Rules, stack: &[Open], order: &[u32], fold: &[u8]) -> bool {
        if !rules.has_kept() {
            return false;
        }
        let folded = |open: &Open| {
            let mut out = Vec::new();
            text::fold_wtf8(self.name(order[open.record as usize] as usize - 1), &mut out);
            out
        };
        let mut comps: Vec<Vec<u8>> = stack.iter().skip(1).map(folded).collect();
        comps.push(fold.to_vec());
        rules.keeps(&comps)
    }

    /// Writes the snapshot and maps it. `at_drive_root` says whether the root is a whole volume, which makes the
    /// built-in rules for `Windows` and the like apply.
    pub fn write(mut self, path: &Path, meta: &Meta, rules: &Rules, at_drive_root: bool) -> io::Result<Base> {
        let n = self.len();
        let parent_node = self.parent_nodes(meta.root_id);
        self.run_start = Chunks::default();
        self.run_parent = Chunks::default();

        // Children per node, in arrival order (counting sort).
        let mut first = vec![0u32; n + 2];
        for &p in parent_node.iter().filter(|&&p| p != NONE) {
            first[p as usize + 1] += 1;
        }
        for i in 1..first.len() {
            first[i] += first[i - 1];
        }
        let mut children = vec![0u32; first[n + 1] as usize];
        for (i, &p) in parent_node.iter().enumerate().filter(|(_, &p)| p != NONE) {
            let at = &mut first[p as usize];
            children[*at as usize] = i as u32 + 1;
            *at += 1;
        }
        drop(parent_node);
        // Every start has moved to the end of its node, which is the start of the next one.
        first.rotate_right(1);
        first[0] = 0;
        let kids = |node: u32| &children[first[node as usize] as usize..first[node as usize + 1] as usize];

        let special = self.special_nodes(rules, &kids);

        // Pre-order walk. Entries that can not be reached from the root (orphans, cycles), excluded
        // subtrees, the content of closed folders and of folders that the user can not list, compiled
        // files and the run-time files of program packages are left out.
        let mut order: Vec<u32> = Vec::with_capacity(n + 1);
        let mut parents: Vec<u32> = Vec::with_capacity(n + 1);
        let mut bias: Vec<i8> = Vec::with_capacity(n + 1);
        let mut ends = vec![0u32; n + 1];
        order.push(0);
        parents.push(NONE);
        bias.push(match special.get(&0) {
            Some(PathRule::Bias(b)) => *b,
            _ => 0,
        });
        let markers = if rules.smart() { self.census(0, &kids).markers } else { 0 };
        let root = Open { record: 0, next: first[0], end: first[1], markers, package: false };
        let mut stack = vec![root];
        let mut fold = Vec::new();
        while let Some(top) = stack.last_mut() {
            if top.next == top.end {
                ends[top.record as usize] = order.len() as u32;
                stack.pop();
                continue;
            }
            let node = children[top.next as usize];
            top.next += 1;
            let (parent, i) = (top.record, node as usize - 1);
            let (beside, packaged) = (top.markers, top.package);
            let parent_bias = bias[parent as usize];
            fold.clear();
            text::fold_wtf8(self.name(i), &mut fold);
            let entry_flags = self.flags.get(i);
            let is_dir = entry_flags & flags::DIR != 0;
            let own = if is_dir {
                let rule = special.get(&node);
                if rule == Some(&PathRule::Exclude) || rules.excludes_name(&fold) {
                    continue;
                }
                match rule {
                    Some(PathRule::Bias(b)) => *b,
                    _ => rules::dir_bias(parent_bias, &fold, parent == 0 && at_drive_root),
                }
            } else {
                if rules.leaves_out(&fold, packaged) {
                    continue;
                }
                rules::file_bias(parent_bias, rules::ext_of(&fold))
            };
            // Whether the folder is closed or part of a package.
            let (mut markers, mut mark) = (0, 0u8);
            if is_dir && rules.smart() {
                let census = match entry_flags & flags::UNLISTED {
                    0 => self.census(node, &kids),
                    _ => Census::default(),
                };
                markers = census.markers;
                let closed = entry_flags & flags::CLOSED != 0 || rules.closes(&fold, beside, markers);
                let package = entry_flags & flags::PACKAGE != 0 || packaged || census.is_package();
                if (closed || package) && !self.kept(rules, &stack, &order, &fold) {
                    mark = if closed { flags::CLOSED } else { flags::PACKAGE };
                }
            }
            if entry_flags & flags::ENGINE != mark {
                self.flags.set(i, entry_flags & !flags::ENGINE | mark);
            }
            let record = order.len() as u32;
            order.push(node);
            parents.push(parent);
            bias.push(own);
            if is_dir && entry_flags & flags::UNLISTED == 0 && mark != flags::CLOSED {
                let (next, end) = (first[node as usize], first[node as usize + 1]);
                stack.push(Open { record, next, end, markers, package: mark == flags::PACKAGE });
            } else {
                ends[record as usize] = record + 1;
            }
        }
        drop(children);
        drop(first);
        ends.truncate(order.len());

        let mut out = Writer::create(path)?;
        out.section(Sect::Parent, &parents)?;
        drop(parents);
        out.section(Sect::End, &ends)?;
        drop(ends);
        out.section(Sect::Bias, &bias)?;
        drop(bias);
        self.write_records(&mut out, order, meta.root_id)?;
        out.finish(meta)
    }

    /// Nodes that a path rule applies to.
    fn special_nodes<'a>(&self, rules: &Rules, kids: &impl Fn(u32) -> &'a [u32]) -> HashMap<u32, PathRule> {
        let mut special = HashMap::new();
        for (comps, rule) in rules.paths() {
            let node = comps.iter().try_fold(0u32, |node, comp| {
                kids(node).iter().copied().find(|&k| {
                    let name = self.name(k as usize - 1);
                    let mut fold = Vec::with_capacity(name.len());
                    name.len() == comp.len() && {
                        text::fold_wtf8(name, &mut fold);
                        fold == *comp
                    }
                })
            });
            if let Some(node) = node {
                special.insert(node, *rule);
            }
        }
        special
    }

    /// The sections that are copied or derived from the entries, in record order. `order` holds the
    /// node of each record.
    fn write_records(mut self, out: &mut Writer, order: Vec<u32>, root_id: u64) -> io::Result<()> {
        let n = order.len();
        let entry = |node: u32| node as usize - 1;

        let modified = std::mem::take(&mut self.modified);
        out.gather(Sect::Modified, &order, |o| if o == 0 { 0 } else { modified.get(entry(o)) })?;
        drop(modified);
        let size = std::mem::take(&mut self.size);
        out.gather(Sect::Size, &order, |o| if o == 0 { NONE } else { size.get(entry(o)) })?;
        drop(size);

        // Folded names, a piece at a time; offsets, masks and extension ids are noted on the way.
        let mut name_off: Vec<u32> = Vec::with_capacity(n + 1);
        let mut masks: Vec<u32> = Vec::with_capacity(n);
        let mut exts: Vec<u16> = Vec::with_capacity(n);
        let mut table: HashMap<Vec<u8>, u16> = HashMap::new();
        let mut ext_off = vec![0u32, 0];
        let mut ext_text = Vec::new();
        let mut at = 0u32;
        out.begin(Sect::Folded);
        for piece in order.chunks(PIECE) {
            let jobs: Vec<Folded> = piece
                .par_chunks(PIECE / 16)
                .map(|nodes| {
                    let mut folded = Vec::with_capacity(nodes.len() * 24);
                    let mut records = Vec::with_capacity(nodes.len());
                    for &node in nodes {
                        let from = folded.len();
                        if node != 0 {
                            text::fold_wtf8(self.name(entry(node)), &mut folded);
                        }
                        let name = &folded[from..];
                        records.push((name.len() as u32, matcher::char_mask(name)));
                        folded.push(0);
                    }
                    (folded, records)
                })
                .collect();
            let mut nodes = piece.iter();
            for (folded, records) in jobs {
                let mut from = 0;
                for ((len, mask), &node) in records.into_iter().zip(&mut nodes) {
                    let name = &folded[from..from + len as usize];
                    from += len as usize + 1;
                    name_off.push(at);
                    at += len + 1;
                    let is_dir = node == 0 || self.flags.get(entry(node)) & flags::DIR != 0;
                    masks.push(if node == 0 { 0 } else { mask });
                    let ext = if is_dir { &[][..] } else { rules::ext_of(name) };
                    exts.push(if ext.is_empty() {
                        EXT_NONE
                    } else if let Some(&id) = table.get(ext) {
                        id
                    } else if ext.len() <= MAX_EXT_LEN && table.len() < EXT_OTHER as usize - 2 {
                        let id = table.len() as u16 + 1;
                        table.insert(ext.to_vec(), id);
                        ext_text.extend_from_slice(ext);
                        ext_off.push(ext_text.len() as u32);
                        id
                    } else {
                        EXT_OTHER
                    });
                }
                out.push(&folded)?;
            }
        }
        out.end()?;
        drop(table);
        name_off.push(at);
        out.section(Sect::NameOff, &name_off)?;
        drop(name_off);
        out.section(Sect::Mask, &masks)?;
        drop(masks);
        out.section(Sect::Ext, &exts)?;
        drop(exts);
        out.section(Sect::ExtOff, &ext_off)?;
        out.section(Sect::ExtText, &ext_text)?;

        out.begin(Sect::Names);
        for piece in order.chunks(PIECE) {
            let parts: Vec<Vec<u8>> = piece
                .par_chunks(PIECE / 16)
                .map(|nodes| {
                    let mut names = Vec::with_capacity(nodes.len() * 24);
                    for &node in nodes {
                        if node != 0 {
                            names.extend_from_slice(self.name(entry(node)));
                        }
                        names.push(0);
                    }
                    names
                })
                .collect();
            for names in parts {
                out.push(&names)?;
            }
        }
        out.end()?;
        self.names = Arena::default();
        self.name_end = Chunks::default();

        let kind = std::mem::take(&mut self.flags);
        out.gather(Sect::Flags, &order, |o| {
            if o == 0 {
                flags::DIR
            } else {
                kind.get(entry(o)) & !flags::UNLISTED
            }
        })?;
        drop(kind);
        let id = std::mem::take(&mut self.id);
        let id_of = |o: u32| if o == 0 { root_id } else { id.get(entry(o)) };
        out.gather(Sect::Id, &order, id_of)?;
        let mut by_id: Vec<(u64, u32)> =
            order.par_iter().enumerate().map(|(r, &o)| (id_of(o), r as u32)).collect();
        drop(id);
        drop(order);
        by_id.par_sort_unstable();
        out.begin(Sect::ById);
        let mut records = Vec::with_capacity(PIECE);
        for piece in by_id.chunks(PIECE) {
            records.clear();
            records.extend(piece.iter().map(|p| p.1));
            out.push(&records)?;
        }
        out.end()
    }
}
