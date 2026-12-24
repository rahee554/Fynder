//! Exclusions as the walk and the watcher see them, and the path hash behind synthetic ids.
use std::collections::{HashMap, HashSet};

use index_engine::provider::{Exclusions, FileId, SYNTHETIC_ID};
use search_core::text::{fold, fold_wtf8, wide_to_wtf8};

pub const FNV_SEED: u64 = 0xCBF2_9CE4_8422_2325;

/// FNV-1a, 64 bit.
pub fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

/// A name in the form that exclusions and path hashes compare.
pub fn folded(name: &[u16]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(name.len());
    wide_to_wtf8(name, &mut raw);
    let mut out = Vec::with_capacity(raw.len());
    fold_wtf8(&raw, &mut out);
    out
}

/// Hash of the path below the root, extended one folded component at a time.
pub fn extend_hash(parent: u64, folded_name: &[u8]) -> u64 {
    fnv1a(fnv1a(parent, b"\\"), folded_name)
}

pub fn synthetic_id(path_hash: u64) -> FileId {
    path_hash | SYNTHETIC_ID
}

#[derive(Default)]
struct Node {
    children: HashMap<Vec<u8>, u32>,
    excluded: bool,
}

/// Position in the tree of excluded paths; `None` once a folder is off all of them.
pub type Trail = Option<u32>;

pub struct Filter {
    names: HashSet<Vec<u8>>,
    nodes: Vec<Node>,
}

impl Filter {
    pub fn new(exclusions: &Exclusions, root: &str) -> Self {
        let names = exclusions.names.iter().map(|n| fold(n).into_bytes()).collect();
        let mut nodes = vec![Node::default()];
        let prefix = format!("{}\\", fold(root));
        for path in &exclusions.paths {
            let path = fold(&path.replace('/', "\\"));
            let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
            let Some(below) = path.strip_prefix(&prefix) else {
                continue;
            };
            let mut at = 0;
            for part in below.split('\\').filter(|p| !p.is_empty()) {
                let next = nodes.len() as u32;
                at = *nodes[at as usize].children.entry(part.as_bytes().to_vec()).or_insert(next);
                if at == next {
                    nodes.push(Node::default());
                }
            }
            if at != 0 {
                nodes[at as usize].excluded = true;
            }
        }
        Filter { names, nodes }
    }

    pub fn root(&self) -> Trail {
        (self.nodes.len() > 1).then_some(0)
    }

    /// For a folder: whether it is excluded, and the trail its children continue from.
    pub fn enter(&self, trail: Trail, folded_name: &[u8]) -> (bool, Trail) {
        let next = trail.and_then(|t| self.nodes[t as usize].children.get(folded_name).copied());
        let excluded =
            self.names.contains(folded_name) || next.is_some_and(|n| self.nodes[n as usize].excluded);
        (excluded, next)
    }

    /// Whether any folder along `components` is excluded.
    pub fn excludes<'a>(&self, components: impl Iterator<Item = &'a [u16]>) -> bool {
        let mut trail = self.root();
        for c in components {
            let (excluded, next) = self.enter(trail, &folded(c));
            if excluded {
                return true;
            }
            trail = next;
        }
        false
    }
}
