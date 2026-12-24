//! Turns an unordered stream of entries into the pre-ordered columns of a snapshot.
use crate::base::{pack_size, pack_time, Columns, NONE};
use crate::provider::{EntrySink, RawEntry};
use crate::rules::{self, PathRule, Rules};
use rayon::prelude::*;
use search_core::{flags, matcher, text};
use std::collections::HashMap;

/// Extension id for "too many different extensions"; such records are matched by name.
pub const EXT_OTHER: u16 = u16::MAX;
/// Extension id of names without one.
pub const EXT_NONE: u16 = 0;
const MAX_EXT_LEN: usize = 16;

/// Collects entries in arrival order.
#[derive(Default)]
pub struct Collector {
    id: Vec<u64>,
    parent: Vec<u64>,
    /// End of each name in `names`.
    name_end: Vec<u32>,
    names: Vec<u8>,
    size: Vec<u32>,
    modified: Vec<u32>,
    flags: Vec<u8>,
    /// Entries refused because a 32-bit limit was reached.
    pub dropped: u64,
}

impl EntrySink for Collector {
    fn push(&mut self, e: RawEntry<'_>) {
        // Room for the longest name, and for one NUL per record later on.
        if self.names.len() + self.id.len() + 4 * 1024 >= NONE as usize || self.id.len() >= NONE as usize - 2
        {
            self.dropped += 1;
            return;
        }
        if e.name.is_empty() {
            return;
        }
        let start = self.names.len();
        text::wide_to_wtf8(e.name, &mut self.names);
        // NUL separates names in the snapshot.
        self.names[start..].iter_mut().filter(|b| **b == 0).for_each(|b| *b = b'?');
        self.id.push(e.id);
        self.parent.push(e.parent);
        self.name_end.push(self.names.len() as u32);
        self.size.push(pack_size(e.size));
        self.modified.push(pack_time(e.modified));
        self.flags.push(e.flags);
    }
}

impl Collector {
    pub fn len(&self) -> usize {
        self.id.len()
    }

    fn name(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.name_end[i - 1] as usize };
        &self.names[start..self.name_end[i] as usize]
    }

    /// Builds the columns. `at_drive_root` says whether the root is a whole volume, which makes the
    /// built-in rules for `Windows` and the like apply.
    pub fn finish(self, root_id: u64, rules: &Rules, at_drive_root: bool) -> Columns {
        let n = self.len();
        // Folders by id. A folder has exactly one name, so the first entry is the only one.
        let mut dirs: Vec<(u64, u32)> = (0..n)
            .into_par_iter()
            .filter(|&i| self.flags[i] & flags::DIR != 0)
            .map(|i| (self.id[i], i as u32))
            .collect();
        dirs.par_sort_unstable();
        // Node numbers: 0 is the root, entry i is node i + 1.
        let parent_node: Vec<u32> = self
            .parent
            .par_iter()
            .map(|&p| {
                if p == root_id {
                    return 0;
                }
                let at = dirs.partition_point(|d| d.0 < p);
                dirs.get(at).filter(|d| d.0 == p).map_or(NONE, |d| d.1 + 1)
            })
            .collect();
        drop(dirs);

        // Children per node, in arrival order (counting sort).
        let mut first = vec![0u32; n + 2];
        for &p in parent_node.iter().filter(|&&p| p != NONE) {
            first[p as usize + 1] += 1;
        }
        for i in 1..first.len() {
            first[i] += first[i - 1];
        }
        let mut next = first.clone();
        let mut children = vec![0u32; first[n + 1] as usize];
        for (i, &p) in parent_node.iter().enumerate().filter(|(_, &p)| p != NONE) {
            let slot = &mut next[p as usize];
            children[*slot as usize] = i as u32 + 1;
            *slot += 1;
        }
        drop(next);
        drop(parent_node);
        let kids = |node: u32| &children[first[node as usize] as usize..first[node as usize + 1] as usize];

        let special = self.special_nodes(rules, &kids);

        // Pre-order walk. Entries that can not be reached from the root (orphans, cycles), excluded
        // subtrees and the content of folders that the user can not list are left out.
        let mut order: Vec<u32> = Vec::with_capacity(n + 1);
        let mut c = Columns::default();
        c.parent.reserve_exact(n + 1);
        c.bias.reserve_exact(n + 1);
        c.end = vec![0; n + 1];
        order.push(0);
        c.parent.push(NONE);
        let root_bias = match special.get(&0) {
            Some(PathRule::Bias(b)) => *b,
            _ => 0,
        };
        c.bias.push(root_bias);
        // (record, next child, end of children)
        let mut stack: Vec<(u32, u32, u32)> = vec![(0, first[0], first[1])];
        let mut fold = Vec::new();
        while let Some(top) = stack.last_mut() {
            if top.1 == top.2 {
                c.end[top.0 as usize] = order.len() as u32;
                stack.pop();
                continue;
            }
            let node = children[top.1 as usize];
            top.1 += 1;
            let (parent, i) = (top.0, node as usize - 1);
            let parent_bias = c.bias[parent as usize];
            fold.clear();
            text::fold_wtf8(self.name(i), &mut fold);
            let is_dir = self.flags[i] & flags::DIR != 0;
            let bias = if is_dir {
                let rule = special.get(&node);
                if rule == Some(&PathRule::Exclude) || rules.excludes_name(&fold) {
                    continue;
                }
                match rule {
                    Some(PathRule::Bias(b)) => *b,
                    _ => rules::dir_bias(parent_bias, &fold, parent == 0 && at_drive_root),
                }
            } else {
                rules::file_bias(parent_bias, rules::ext_of(&fold))
            };
            let record = order.len() as u32;
            order.push(node);
            c.parent.push(parent);
            c.bias.push(bias);
            if is_dir && self.flags[i] & flags::UNLISTED == 0 {
                stack.push((record, first[node as usize], first[node as usize + 1]));
            } else {
                c.end[record as usize] = record + 1;
            }
        }
        drop(children);
        drop(first);
        c.end.truncate(order.len());
        self.fill(order, root_id, c)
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

    /// Copies the per-record data into record order.
    fn fill(self, order: Vec<u32>, root_id: u64, mut c: Columns) -> Columns {
        let n = order.len();
        let entry = |node: u32| node as usize - 1;
        c.name_off = Vec::with_capacity(n + 1);
        let mut at = 0u32;
        for &node in &order {
            c.name_off.push(at);
            at += if node == 0 { 1 } else { self.name(entry(node)).len() as u32 + 1 };
        }
        c.name_off.push(at);

        let pick = |src: &[u32], root: u32| -> Vec<u32> {
            order.par_iter().map(|&o| if o == 0 { root } else { src[entry(o)] }).collect()
        };
        c.size = pick(&self.size, NONE);
        c.modified = pick(&self.modified, 0);
        c.flags = order
            .par_iter()
            .map(|&o| if o == 0 { flags::DIR } else { self.flags[entry(o)] & !flags::UNLISTED })
            .collect();
        c.id = order.par_iter().map(|&o| if o == 0 { root_id } else { self.id[entry(o)] }).collect();
        let mut by_id: Vec<(u64, u32)> = c.id.par_iter().enumerate().map(|(i, &id)| (id, i as u32)).collect();
        by_id.par_sort_unstable();
        c.by_id = by_id.par_iter().map(|p| p.1).collect();
        drop(by_id);

        // Names, folded names and masks, in chunks of records whose output ranges are disjoint.
        const CHUNK: usize = 16 * 1024;
        c.names = vec![0; at as usize];
        c.folded = vec![0; at as usize];
        c.mask = vec![0; n];
        let mut jobs = Vec::new();
        let (mut names, mut folded, mut masks) = (&mut c.names[..], &mut c.folded[..], &mut c.mask[..]);
        for (k, chunk) in order.chunks(CHUNK).enumerate() {
            let from = c.name_off[k * CHUNK];
            let len = (c.name_off[k * CHUNK + chunk.len()] - from) as usize;
            let (a, rest) = names.split_at_mut(len);
            names = rest;
            let (b, rest) = folded.split_at_mut(len);
            folded = rest;
            let (m, rest) = masks.split_at_mut(chunk.len());
            masks = rest;
            jobs.push((chunk, a, b, m));
        }
        jobs.into_par_iter().for_each(|(chunk, names, folded, masks)| {
            let mut at = 0;
            let mut buf = Vec::new();
            for (&node, mask) in chunk.iter().zip(masks) {
                if node != 0 {
                    let name = self.name(entry(node));
                    let to = at..at + name.len();
                    buf.clear();
                    text::fold_wtf8(name, &mut buf);
                    names[to.clone()].copy_from_slice(name);
                    folded[to].copy_from_slice(&buf);
                    *mask = matcher::char_mask(&buf);
                    at += name.len();
                }
                at += 1;
            }
        });

        // Extension ids.
        let mut table: HashMap<&[u8], u16> = HashMap::new();
        c.ext_off = vec![0, 0];
        c.ext = Vec::with_capacity(n);
        for i in 0..n {
            let ext = if c.flags[i] & flags::DIR != 0 {
                &[][..]
            } else {
                rules::ext_of(&c.folded[c.name_off[i] as usize..c.name_off[i + 1] as usize - 1])
            };
            let id = if ext.is_empty() {
                EXT_NONE
            } else if let Some(&id) = table.get(ext) {
                id
            } else if ext.len() <= MAX_EXT_LEN && table.len() < EXT_OTHER as usize - 2 {
                let id = table.len() as u16 + 1;
                table.insert(ext, id);
                c.ext_text.extend_from_slice(ext);
                c.ext_off.push(c.ext_text.len() as u32);
                id
            } else {
                EXT_OTHER
            };
            c.ext.push(id);
        }
        c
    }
}
