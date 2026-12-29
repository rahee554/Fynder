//! One volume while it is live: the immutable base plus everything that changed since.
//!
//! Node numbers: `0..base` are base records, `base..` are slots of the delta. A base record that was
//! renamed, moved or deleted has its `dead` bit set; if it lives on, an override slot replaces it.
//! Parents are always stored as the *original* node number (the base record for overridden folders),
//! so the children of a renamed or moved folder need no update.
use crate::base::{pack_size, pack_time, Base, View, NONE};
use crate::builder::Collector;
use crate::provider::{Change, OwnedEntry, VolumeInfo};
use crate::rules::{self, PathRule, Rules};
use crate::smart;
use search_core::{flags, matcher, text};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

/// Longest parent chain that is followed; protects against cycles from out-of-order changes.
const MAX_DEPTH: usize = 512;

pub struct Slot {
    pub id: u64,
    /// Original node number of the parent.
    pub parent: u32,
    /// The name, and after it the folded name, which has the same length.
    text: Box<[u8]>,
    pub size: u32,
    pub modified: u32,
    pub mask: u32,
    pub flags: u8,
    pub bias: i8,
    pub alive: bool,
    /// The base record this one overrides, or `NONE`.
    pub base: u32,
    /// The next slot with the same id, among those that override nothing.
    pub(crate) next_same_id: u32,
}

impl Slot {
    /// A live record that overrides nothing.
    pub(crate) fn new(
        id: u64,
        parent: u32,
        name: &[u8],
        folded: &[u8],
        (size, modified, flags): (u32, u32, u8),
        bias: i8,
    ) -> Slot {
        Slot {
            id,
            parent,
            mask: matcher::char_mask(folded),
            text: [name, folded].concat().into(),
            size,
            modified,
            flags,
            bias,
            alive: true,
            base: NONE,
            next_same_id: NONE,
        }
    }
    pub fn name(&self) -> &[u8] {
        &self.text[..self.text.len() / 2]
    }
    pub fn folded(&self) -> &[u8] {
        &self.text[self.text.len() / 2..]
    }
}

/// New metadata of a base record whose name and place did not change.
#[derive(Clone, Copy)]
pub struct MetaPatch {
    pub size: u32,
    pub modified: u32,
    pub flags: u8,
    pub bias: i8,
}

pub struct State {
    pub info: VolumeInfo,
    pub base: Arc<Base>,
    pub rules: Rules,
    pub generation: u32,
    /// One bit per base record.
    pub(crate) dead: Vec<u64>,
    pub(crate) dead_count: usize,
    pub slots: Vec<Slot>,
    /// Base record -> slot that replaces it.
    pub(crate) overrides: HashMap<u32, u32>,
    /// Base folders that have an override, in record order.
    pub(crate) moved_dirs: BTreeSet<u32>,
    /// First slot for an id that is not an override; more through `next_same_id`.
    pub(crate) slot_by_id: HashMap<u64, u32>,
    /// Original node number of a folder -> how many live slots are directly in it.
    pub(crate) slot_children: HashMap<u32, u32>,
    pub patches: HashMap<u32, MetaPatch>,
    pub(crate) live_slots: usize,
}

/// A folder that appeared under an id the index did not know. Its content may have been there before
/// (moved in from an excluded place), so the caller should list it.
pub type NewDirs = Vec<u32>;

impl State {
    pub fn new(info: VolumeInfo, base: Arc<Base>, rules: Rules, generation: u32) -> State {
        let words = base.len().div_ceil(64);
        State {
            info,
            base,
            rules,
            generation,
            dead: vec![0; words],
            dead_count: 0,
            slots: Vec::new(),
            overrides: HashMap::new(),
            moved_dirs: BTreeSet::new(),
            slot_by_id: HashMap::new(),
            slot_children: HashMap::new(),
            patches: HashMap::new(),
            live_slots: 0,
        }
    }

    #[inline]
    pub fn n(&self) -> u32 {
        self.base.len() as u32
    }
    #[inline]
    pub fn is_dead(&self, i: u32) -> bool {
        self.dead.get(i as usize / 64).is_some_and(|w| w >> (i % 64) & 1 != 0)
    }
    /// Number of live records without the root.
    pub fn live(&self) -> usize {
        self.base.len() - self.dead_count + self.live_slots - 1
    }
    /// How much there is to compact.
    pub fn delta_size(&self) -> usize {
        self.slots.len() + self.dead_count + self.patches.len()
    }

    /// Where the record with this original node number lives now.
    #[inline]
    pub fn current(&self, i: u32) -> Option<u32> {
        let n = self.n();
        if i < n {
            if !self.is_dead(i) {
                return Some(i);
            }
            let s = *self.overrides.get(&i)?;
            return self.slots[s as usize].alive.then_some(n + s);
        }
        self.slots.get((i - n) as usize)?.alive.then_some(i)
    }

    /// Original node number: the one children refer to.
    pub(crate) fn original(&self, node: u32) -> u32 {
        match self.slot(node) {
            Some(s) if s.base != NONE => s.base,
            _ => node,
        }
    }

    pub fn slot(&self, node: u32) -> Option<&Slot> {
        node.checked_sub(self.n()).and_then(|s| self.slots.get(s as usize))
    }

    /// Original node number of the parent of a current node.
    #[inline]
    pub fn parent(&self, v: &View, node: u32) -> u32 {
        match self.slot(node) {
            Some(s) => s.parent,
            None => v.parent.get(node as usize).copied().unwrap_or(NONE),
        }
    }
    pub fn folded<'a>(&'a self, v: &View<'a>, node: u32) -> &'a [u8] {
        self.slot(node).map_or_else(|| v.folded(node as usize), Slot::folded)
    }
    pub fn name<'a>(&'a self, v: &View<'a>, node: u32) -> &'a [u8] {
        self.slot(node).map_or_else(|| v.name(node as usize), Slot::name)
    }
    pub fn id(&self, v: &View, node: u32) -> u64 {
        self.slot(node).map_or_else(|| v.id.get(node as usize).copied().unwrap_or(0), |s| s.id)
    }
    pub fn bias(&self, v: &View, node: u32) -> i8 {
        if let Some(s) = self.slot(node) {
            return s.bias;
        }
        match self.patches.get(&node) {
            Some(p) => p.bias,
            None => v.bias.get(node as usize).copied().unwrap_or(0),
        }
    }
    pub fn meta(&self, v: &View, node: u32) -> MetaPatch {
        if let Some(s) = self.slot(node) {
            return MetaPatch { size: s.size, modified: s.modified, flags: s.flags, bias: s.bias };
        }
        if let Some(p) = self.patches.get(&node) {
            return *p;
        }
        let i = node as usize;
        MetaPatch {
            size: v.size.get(i).copied().unwrap_or(NONE),
            modified: v.modified.get(i).copied().unwrap_or(0),
            flags: v.flags.get(i).copied().unwrap_or(0),
            bias: v.bias.get(i).copied().unwrap_or(0),
        }
    }

    /// Nodes from `node` up to (without) the root. `None` when a folder on the way is gone.
    pub fn chain(&self, v: &View, node: u32) -> Option<Vec<u32>> {
        let mut out = Vec::with_capacity(12);
        let mut at = node;
        while at != 0 {
            out.push(at);
            if out.len() > MAX_DEPTH {
                return None;
            }
            at = self.current(self.parent(v, at))?;
        }
        Some(out)
    }

    /// WTF-8 path without the root part, and the offset of the last component.
    pub fn rel_path(&self, v: &View, node: u32) -> Option<(Vec<u8>, usize)> {
        let chain = self.chain(v, node)?;
        let mut out = Vec::with_capacity(chain.len() * 16);
        let mut last = 0;
        for &c in chain.iter().rev() {
            out.push(b'\\');
            last = out.len();
            out.extend_from_slice(self.name(v, c));
        }
        Some((out, last))
    }

    pub(crate) fn is_dir(&self, v: &View, node: u32) -> bool {
        self.meta(v, node).flags & flags::DIR != 0
    }

    /// Current children of a folder given by its original node number.
    pub fn children(&self, v: &View, dir: u32) -> Vec<u32> {
        let mut out = Vec::new();
        if dir < self.n() {
            let range = v.subtree(dir as usize);
            let mut i = range.start + 1;
            while i < range.end {
                if !self.is_dead(i as u32) {
                    out.push(i as u32);
                }
                i = v.subtree(i).end;
            }
        }
        if self.slot_children.get(&dir).is_some_and(|&c| c > 0) {
            let n = self.n();
            let slots = self.slots.iter().enumerate();
            out.extend(slots.filter(|(_, s)| s.alive && s.parent == dir).map(|(k, _)| n + k as u32));
        }
        out
    }

    /// Like `!children().is_empty()`. For a folder that is new here the counter answers, without
    /// looking at every slot.
    pub fn has_children(&self, v: &View, node: u32) -> bool {
        match self.slot(node) {
            Some(s) if s.base == NONE => self.slot_children.get(&node).is_some_and(|&c| c > 0),
            _ => !self.children(v, self.original(node)).is_empty(),
        }
    }

    fn child_named(&self, v: &View, dir: u32, folded: &[u8]) -> Option<u32> {
        if dir < self.n() {
            let range = v.subtree(dir as usize);
            let mut i = range.start + 1;
            while i < range.end {
                if v.folded(i) == folded && !self.is_dead(i as u32) {
                    return Some(i as u32);
                }
                i = v.subtree(i).end;
            }
        }
        if self.slot_children.get(&dir).is_none_or(|&c| c == 0) {
            return None;
        }
        let at = self.slots.iter().position(|s| s.alive && s.parent == dir && s.folded() == folded)?;
        Some(self.n() + at as u32)
    }

    /// Follows folded path components from the root. Returns the original node number.
    pub fn lookup(&self, v: &View, comps: &[Vec<u8>]) -> Option<u32> {
        comps.iter().try_fold(0u32, |dir, c| self.child_named(v, dir, c).map(|n| self.original(n)))
    }

    /// Current nodes with this file id.
    pub(crate) fn nodes_with<'a>(&'a self, v: &View<'a>, id: u64) -> impl Iterator<Item = u32> + 'a {
        let n = self.n();
        let first = self.slot_by_id.get(&id).copied();
        let next = |&s: &u32| Some(self.slots.get(s as usize)?.next_same_id).filter(|&s| s != NONE);
        let slots = std::iter::successors(first, next)
            .filter(|&s| self.slots.get(s as usize).is_some_and(|s| s.alive));
        v.find_id(id).filter_map(|i| self.current(i)).chain(slots.map(move |s| n + s))
    }

    fn nodes_of(&self, v: &View, id: u64) -> Vec<u32> {
        self.nodes_with(v, id).collect()
    }

    /// Every current node but the root.
    pub(crate) fn live_nodes(&self) -> impl Iterator<Item = u32> + '_ {
        let n = self.n();
        let base = (1..n).filter(|&i| !self.is_dead(i));
        let slots = self.slots.iter().enumerate().filter(|(_, s)| s.alive);
        base.chain(slots.map(move |(k, _)| n + k as u32))
    }

    /// Original numbers of the folders that are not where the snapshot has them.
    pub(crate) fn moved_folders(&self) -> Vec<u32> {
        let n = self.n();
        let new = self.slots.iter().enumerate().filter(|(_, s)| s.alive && s.base == NONE);
        let new = new.filter(|(_, s)| s.flags & flags::DIR != 0).map(|(k, _)| n + k as u32);
        self.moved_dirs.iter().copied().chain(new).collect()
    }

    /// The node for a stable id, if it exists (the first name of a hard-linked file).
    pub fn node_by_id(&self, v: &View, id: u64) -> Option<u32> {
        if id == v.id.first().copied().unwrap_or(0) {
            return Some(0);
        }
        self.nodes_with(v, id).next()
    }

    // ---- scopes -------------------------------------------------------------------------------

    /// The base records that are below `dir` (an original node number, itself included) right now, as
    /// ranges. Slots are not covered; test them with [`State::is_below`].
    ///
    /// Every overridden folder splits its base range off the surrounding one, because it may have
    /// moved; whether a part belongs to `dir` follows from its current parent chain.
    pub fn ranges_below(&self, v: &View, dir: u32) -> Vec<Range<u32>> {
        let range = |i: u32| {
            let r = v.subtree(i as usize);
            r.start as u32..r.end as u32
        };
        if dir == 0 {
            return vec![range(0)];
        }
        let mut out = Vec::new();
        let mut roots: Vec<u32> = Vec::new();
        if dir < self.n() {
            roots.push(dir);
        }
        for &m in &self.moved_dirs {
            if m != dir && self.current(m).is_some_and(|c| self.is_below(v, c, dir)) {
                roots.push(m);
            }
        }
        for r in roots {
            let whole = range(r);
            let mut from = whole.start;
            for &hole in self.moved_dirs.range(whole.start + 1..whole.end) {
                if hole >= from {
                    if hole > from {
                        out.push(from..hole);
                    }
                    from = range(hole).end;
                }
            }
            if from < whole.end {
                out.push(from..whole.end);
            }
        }
        out.sort_by_key(|r| r.start);
        out
    }

    /// Is the current node `node` equal to or below `dir` (original node number)?
    pub fn is_below(&self, v: &View, node: u32, dir: u32) -> bool {
        dir == 0
            || self.chain(v, node).is_some_and(|c| c.iter().any(|&x| x == dir || self.original(x) == dir))
    }

    // ---- changes ------------------------------------------------------------------------------

    fn kill_base(&mut self, i: u32) {
        let (w, bit) = (i as usize / 64, 1u64 << (i % 64));
        if self.dead[w] & bit == 0 {
            self.dead[w] |= bit;
            self.dead_count += 1;
            self.patches.remove(&i);
        }
    }

    fn kill_slot(&mut self, s: u32) {
        let slot = &mut self.slots[s as usize];
        if !slot.alive {
            return;
        }
        slot.alive = false;
        slot.text = Box::default();
        let parent = slot.parent;
        self.live_slots -= 1;
        if let Some(c) = self.slot_children.get_mut(&parent) {
            *c = c.saturating_sub(1);
        }
    }

    /// Removes a node and, for a folder, everything below it.
    fn kill(&mut self, node: u32) {
        let base = self.base.clone();
        let v = base.view();
        let original = self.original(node);
        if self.is_dir(&v, node) {
            let ranges = self.ranges_below(&v, original);
            // Slots below: only look when some folder in the subtree has slots at all.
            let n = self.n();
            let inside = |i: u32| i >= n || ranges.iter().any(|r| r.contains(&i));
            if self.slot_children.iter().any(|(&d, &c)| c > 0 && (d == original || inside(d))) {
                let below: Vec<u32> = (0..self.slots.len() as u32)
                    .filter(|&s| self.slots[s as usize].alive && self.is_below(&v, n + s, original))
                    .collect();
                below.into_iter().for_each(|s| self.kill_slot(s));
            }
            for r in ranges {
                r.for_each(|i| self.kill_base(i));
            }
        }
        match node.checked_sub(self.n()) {
            Some(s) => self.kill_slot(s),
            None => self.kill_base(node),
        }
    }

    /// Removes what is below a folder and not among `seen`, the ids that the disk has there. What is in
    /// `unread` folders stays.
    pub(crate) fn forget_below(&mut self, dir: u32, seen: &HashSet<u64>, unread: &HashSet<u64>) {
        let base = self.base.clone();
        let v = base.view();
        let mut folders = vec![dir];
        while let Some(dir) = folders.pop() {
            for child in self.children(&v, dir) {
                let id = self.id(&v, child);
                if !seen.contains(&id) {
                    self.kill(child);
                } else if self.is_dir(&v, child) && !unread.contains(&id) {
                    folders.push(self.original(child));
                }
            }
        }
    }

    pub fn apply(&mut self, change: Change, new_dirs: &mut NewDirs) {
        let base = self.base.clone();
        let v = base.view();
        match change {
            Change::Upsert(e) => self.upsert(&v, e, None, new_dirs),
            Change::Delete(id) => {
                for node in self.nodes_of(&v, id) {
                    // A previous round may have removed it together with its parent.
                    if node != 0 && self.current(node) == Some(node) {
                        self.kill(node);
                    }
                }
            }
            Change::UpsertPath { path, entry } => {
                let mut comps = split(&path);
                if comps.pop().is_none() {
                    return;
                }
                if let Some(parent) = self.lookup(&v, &comps) {
                    self.upsert(&v, entry, Some(parent), new_dirs);
                }
            }
            Change::Listing { id, listable } => {
                for node in self.nodes_of(&v, id) {
                    let kind = flags::DIR | flags::REPARSE | flags::CLOSED;
                    let folder = self.meta(&v, node).flags & kind == flags::DIR;
                    if node == 0 || !folder || self.current(node) != Some(node) {
                        continue;
                    }
                    if !listable {
                        for child in self.children(&v, self.original(node)) {
                            self.kill(child);
                        }
                    } else if !self.has_children(&v, node) {
                        new_dirs.push(node);
                    }
                }
            }
            Change::DeletePath { path } => {
                let comps = split(&path);
                if comps.is_empty() {
                    return;
                }
                if let Some(node) = self.lookup(&v, &comps).and_then(|o| self.current(o)) {
                    self.kill(node);
                }
            }
        }
    }

    /// `parent`: original node number when the change came with a path.
    fn upsert(&mut self, v: &View, e: OwnedEntry, parent: Option<u32>, new_dirs: &mut NewDirs) {
        if e.id == self.info.root_id || e.name.is_empty() {
            return;
        }
        let by_path = parent.is_some();
        let is_dir = e.flags & flags::DIR != 0;
        let mut name = Vec::with_capacity(e.name.len());
        text::wide_to_wtf8(&e.name, &mut name);
        name.iter_mut().filter(|b| **b == 0).for_each(|b| *b = b'?');
        let mut folded = Vec::with_capacity(name.len());
        text::fold_wtf8(&name, &mut folded);

        let mut existing = self.nodes_of(v, e.id);
        // A file that is now a folder, or the other way round (a path hash keeps its id then), is
        // not the same record: what the old one had, its content and its rank, goes with it.
        let (mut existing, other): (Vec<u32>, Vec<u32>) =
            existing.drain(..).partition(|&n| self.is_dir(v, n) == is_dir);
        other.into_iter().for_each(|n| self.kill(n));
        let parent = parent.or_else(|| {
            let p = self.node_by_id(v, e.parent)?;
            self.is_dir(v, p).then(|| self.original(p))
        });
        let place = parent.and_then(|p| {
            let inherited = self.bias(v, self.current(p)?);
            Some((p, self.place_bias(v, p, inherited, &folded, is_dir)?))
        });
        // What is in a closed folder, a compiled file and a run-time file in a package are not indexed.
        let around = place.and_then(|(p, _)| Some(self.meta(v, self.current(p)?).flags)).unwrap_or(0);
        let left_out = around & flags::CLOSED != 0
            || !is_dir && self.rules.leaves_out(&folded, around & flags::PACKAGE != 0);
        let Some((parent, bias)) = place.filter(|_| !left_out) else {
            // Moved to a place that is not indexed.
            existing.into_iter().for_each(|n| self.kill(n));
            return;
        };
        if by_path {
            // The name may have belonged to another file before (delete + create).
            if let Some(old) = self.child_named(v, parent, &folded).filter(|n| !existing.contains(n)) {
                let same_kind = self.is_dir(v, old) == is_dir;
                if same_kind && (e.id & crate::provider::SYNTHETIC_ID != 0 || e.id == 0) {
                    existing = vec![old];
                } else {
                    self.kill(old);
                }
            }
        }
        let (size, modified) = (pack_size(e.size), pack_time(e.modified));
        let same_place = existing
            .iter()
            .copied()
            .find(|&n| self.parent(v, n) == parent && self.folded(v, n) == folded.as_slice());
        if let Some(node) = same_place {
            if self.name(v, node) == name.as_slice() {
                let old = self.meta(v, node);
                let size = if e.size.is_some() { size } else { old.size };
                let modified = if e.modified.is_some() { modified } else { old.modified };
                self.set_meta(v, node, (size, modified, e.flags & !flags::ENGINE));
                return;
            }
        }
        // A single name (or a pure case change) moves; a further name of a linked file is added.
        let replaces = same_place.or(if existing.len() == 1 { Some(existing[0]) } else { None });
        let old_meta = replaces.map(|n| self.meta(v, n));
        let old_bits = old_meta.map_or(0, |m| m.flags & flags::ENGINE);
        let bits = match is_dir && self.rules.smart() {
            true => self.folder_bits(v, parent, &folded, around, replaces),
            false => 0,
        };
        let meta = (
            if e.size.is_none() { old_meta.map_or(NONE, |m| m.size) } else { size },
            if e.modified.is_none() { old_meta.map_or(0, |m| m.modified) } else { modified },
            e.flags & !flags::ENGINE | bits,
        );
        let slot = Slot::new(e.id, parent, &name, &folded, meta, bias);
        let node = self.insert(replaces, slot, new_dirs);
        if !is_dir {
            if self.rules.smart() {
                self.evidence(v, parent, smart::marker(&folded));
            }
        } else if replaces.is_some() {
            // A folder that was renamed or moved, and what was in it until now.
            if bits & flags::CLOSED != 0 {
                self.close(v, node);
            } else if old_bits & flags::CLOSED != 0 {
                if e.flags & flags::REPARSE == 0 {
                    new_dirs.push(node);
                }
                if bits & flags::PACKAGE != 0 {
                    self.set_bits(v, node, flags::PACKAGE);
                }
            } else if bits & flags::PACKAGE != 0 && old_bits & flags::PACKAGE == 0 {
                self.package(v, node);
            }
        }
    }

    // ---- closed folders and program packages --------------------------------------------------

    /// The bits of a folder that appears, or is renamed or moved, to `parent`, whose flags are
    /// `around`. A new folder has no content yet, so only its name and what is beside it count.
    fn folder_bits(&self, v: &View, parent: u32, folded: &[u8], around: u8, old: Option<u32>) -> u8 {
        if self.is_kept(v, parent, folded) {
            return 0;
        }
        let beside = |dir: u32, name: &[u8]| match smart::sibling_evidence(name) {
            0 => 0,
            _ => self.markers_in(v, dir),
        };
        let (mut closed, mut package) = (false, around & flags::PACKAGE != 0);
        if let Some(node) = old {
            let (bits, from) = (self.meta(v, node).flags, self.parent(v, node));
            // Closed, but not by its name or neighbours: by what is in it, which comes along.
            let name = self.folded(v, node);
            closed = bits & flags::CLOSED != 0 && !self.rules.closes(name, beside(from, name), 0);
            let from_flags = self.current(from).map_or(0, |p| self.meta(v, p).flags);
            package |= bits & flags::PACKAGE != 0 && from_flags & flags::PACKAGE == 0;
        }
        if closed || self.rules.closes(folded, beside(parent, folded), 0) {
            flags::CLOSED
        } else if package {
            flags::PACKAGE
        } else {
            0
        }
    }

    /// Is the folder `folded` in `dir` one to leave as it is?
    fn is_kept(&self, v: &View, dir: u32, folded: &[u8]) -> bool {
        if !self.rules.has_kept() {
            return false;
        }
        let Some(chain) = self.current(dir).and_then(|d| self.chain(v, d)) else { return false };
        let mut comps: Vec<Vec<u8>> = chain.iter().rev().map(|&c| self.folded(v, c).to_vec()).collect();
        comps.push(folded.to_vec());
        self.rules.keeps(&comps)
    }

    fn markers_in(&self, v: &View, dir: u32) -> smart::Marks {
        let files = self.children(v, dir).into_iter().filter(|&c| !self.is_dir(v, c));
        files.fold(0, |m, c| m | smart::marker(self.name(v, c)))
    }

    /// A file that is evidence appeared in `dir`: close what it proves closed. Evidence that goes is
    /// only noticed by the next scan.
    fn evidence(&mut self, v: &View, dir: u32, marker: smart::Marks) {
        if marker == 0 {
            return;
        }
        let Some(node) = self.current(dir) else { return };
        if marker & smart::OWN != 0 {
            if dir != 0 && !self.is_kept(v, self.parent(v, node), self.folded(v, node)) {
                self.close(v, node);
            }
            return;
        }
        for child in self.children(v, dir) {
            let name = self.folded(v, child);
            if self.is_dir(v, child)
                && smart::sibling_evidence(name) & marker != 0
                && !self.is_kept(v, dir, name)
            {
                self.close(v, child);
            }
        }
    }

    /// Takes what is in a folder out of the index and marks it closed.
    pub(crate) fn close(&mut self, v: &View, node: u32) {
        for child in self.children(v, self.original(node)) {
            self.kill(child);
        }
        self.set_bits(v, node, flags::CLOSED);
    }

    /// Marks a folder and those below it as part of a program package and drops the run-time files.
    pub(crate) fn package(&mut self, v: &View, node: u32) {
        let mut folders = vec![node];
        while let Some(node) = folders.pop() {
            if self.meta(v, node).flags & flags::CLOSED != 0 {
                continue;
            }
            self.set_bits(v, node, flags::PACKAGE);
            let dir = self.original(node);
            for child in self.children(v, dir) {
                if self.is_dir(v, child) {
                    if !self.is_kept(v, dir, self.folded(v, child)) {
                        folders.push(child);
                    }
                } else if smart::is_runtime_file(self.folded(v, child)) {
                    self.kill(child);
                }
            }
        }
    }

    /// [`State::package`] for the folder with this id, unless it is the root or one to leave alone.
    pub(crate) fn package_folder(&mut self, id: u64) {
        let base = self.base.clone();
        let v = base.view();
        for node in self.nodes_of(&v, id) {
            if node != 0
                && self.current(node) == Some(node)
                && self.is_dir(&v, node)
                && !self.is_kept(&v, self.parent(&v, node), self.folded(&v, node))
            {
                self.package(&v, node);
            }
        }
    }

    /// Replaces the engine's own flag bits of a record.
    pub(crate) fn set_bits(&mut self, v: &View, node: u32, bits: u8) {
        let mut m = self.meta(v, node);
        if m.flags & flags::ENGINE == bits {
            return;
        }
        m.flags = m.flags & !flags::ENGINE | bits;
        match self.slot_index(node) {
            Some(s) => self.slots[s].flags = m.flags,
            None => {
                self.patches.insert(node, m);
            }
        }
    }

    /// Adds a slot, in place of the node `replaces` when there is one. Returns its node number.
    fn insert(&mut self, replaces: Option<u32>, mut slot: Slot, new_dirs: &mut NewDirs) -> u32 {
        let (parent, id) = (slot.parent, slot.id);
        let is_dir = slot.flags & flags::DIR != 0;
        *self.slot_children.entry(parent).or_default() += 1;
        match replaces {
            Some(node) if self.slot_index(node).is_some() => {
                // Reuse the slot, so that children keep pointing at it.
                let s = node - self.n();
                let old = &mut self.slots[s as usize];
                (slot.base, slot.next_same_id) = (old.base, old.next_same_id);
                let old_parent = std::mem::replace(old, slot).parent;
                if let Some(c) = self.slot_children.get_mut(&old_parent) {
                    *c = c.saturating_sub(1);
                }
                node
            }
            Some(node) => {
                let s = self.slots.len() as u32;
                self.kill_base(node);
                slot.base = node;
                self.overrides.insert(node, s);
                if is_dir {
                    self.moved_dirs.insert(node);
                }
                self.slots.push(slot);
                self.live_slots += 1;
                self.n() + s
            }
            None => {
                let s = self.slots.len() as u32;
                slot.next_same_id = self.slot_by_id.insert(id, s).unwrap_or(NONE);
                let list = is_dir && slot.flags & (flags::REPARSE | flags::CLOSED) == 0;
                self.slots.push(slot);
                self.live_slots += 1;
                if list {
                    new_dirs.push(self.n() + s);
                }
                self.n() + s
            }
        }
    }

    // ---- exact changes, for a comparing scan --------------------------------------------------

    /// Puts a record where its `parent` says, in place of the node `old` of the same file. Its rank
    /// is worked out here. `None` when the rules leave it out.
    pub(crate) fn place(&mut self, v: &View, old: Option<u32>, mut slot: Slot) -> Option<u32> {
        if let Some(node) = old {
            if self.parent(v, node) == slot.parent && self.name(v, node) == slot.name() {
                self.set_meta(v, node, (slot.size, slot.modified, slot.flags));
                return Some(node);
            }
        }
        let inherited = self.bias(v, self.current(slot.parent)?);
        let is_dir = slot.flags & flags::DIR != 0;
        slot.bias = self.place_bias(v, slot.parent, inherited, slot.folded(), is_dir)?;
        Some(self.insert(old, slot, &mut Vec::new()))
    }

    /// `flags` as a source gives them: the engine's own bits stay as they are.
    fn set_meta(&mut self, v: &View, node: u32, (size, modified, flags): (u32, u32, u8)) {
        let now = self.meta(v, node);
        let flags = flags | now.flags & flags::ENGINE;
        if (now.size, now.modified, now.flags) == (size, modified, flags) {
            return;
        }
        match self.slot_index(node) {
            Some(s) => {
                let s = &mut self.slots[s];
                (s.size, s.modified, s.flags) = (size, modified, flags);
            }
            None => {
                let bias = self.bias(v, node);
                self.patches.insert(node, MetaPatch { size, modified, flags, bias });
            }
        }
    }

    pub(crate) fn set_bias(&mut self, node: u32, bias: i8) {
        match self.slot_index(node) {
            Some(s) => self.slots[s].bias = bias,
            None => {
                let base = self.base.clone();
                let meta = self.meta(&base.view(), node);
                self.patches.insert(node, MetaPatch { bias, ..meta });
            }
        }
    }

    /// Removes this one record; what is below it has to be removed as well.
    pub(crate) fn remove(&mut self, node: u32) {
        match node.checked_sub(self.n()) {
            Some(s) => self.kill_slot(s),
            None => self.kill_base(node),
        }
    }

    fn slot_index(&self, node: u32) -> Option<usize> {
        node.checked_sub(self.n()).map(|s| s as usize)
    }

    /// Bias for an entry in `parent`, whose bias is `inherited`; `None` when the rules exclude it.
    pub(crate) fn place_bias(
        &self,
        v: &View,
        parent: u32,
        inherited: i8,
        folded: &[u8],
        is_dir: bool,
    ) -> Option<i8> {
        let parent_node = self.current(parent)?;
        if !is_dir {
            return Some(rules::file_bias(inherited, rules::ext_of(folded)));
        }
        if self.rules.excludes_name(folded) {
            return None;
        }
        if self.rules.may_match_leaf(folded) {
            let chain = self.chain(v, parent_node)?;
            let mut comps: Vec<Vec<u8>> = chain.iter().rev().map(|&c| self.folded(v, c).to_vec()).collect();
            comps.push(folded.to_vec());
            match self.rules.for_path(&comps) {
                Some(PathRule::Exclude) => return None,
                Some(PathRule::Bias(b)) => return Some(b),
                None => {}
            }
        }
        Some(rules::dir_bias(inherited, folded, parent == 0 && self.info.is_drive()))
    }

    // ---- export -------------------------------------------------------------------------------

    /// Feeds every live record to a collector, for compaction.
    pub fn export(&self, sink: &mut Collector) {
        let v = self.base.view();
        for node in self.live_nodes() {
            let Some(parent) = self.current(self.parent(&v, node)) else { continue };
            let m = self.meta(&v, node);
            let (id, parent) = (self.id(&v, node), self.id(&v, parent));
            sink.push_packed(id, parent, self.name(&v, node), m.size, m.modified, m.flags);
        }
    }
}

/// Folded components of a relative UTF-16 path.
fn split(path: &[u16]) -> Vec<Vec<u8>> {
    path.split(|&c| c == b'\\' as u16)
        .filter(|c| !c.is_empty())
        .map(|c| {
            let (mut raw, mut folded) = (Vec::new(), Vec::new());
            text::wide_to_wtf8(c, &mut raw);
            text::fold_wtf8(&raw, &mut folded);
            folded
        })
        .collect()
}
