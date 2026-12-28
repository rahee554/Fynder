//! Which folders are indexed and how much a place counts for ranking.
//!
//! The bias of a record is a signed byte, added to its match score times [`BIAS_SCALE`]. It is
//! inherited: a folder passes its own on to everything below it. That keeps build output and system
//! internals below the user's own files without looking at a path while searching.
use crate::base::checksum;
use crate::provider::Exclusions;
use crate::smart::{self, Marks, Policy};
use search_core::{flags, text};
use std::collections::HashSet;
use std::sync::Arc;

pub const BIAS_SCALE: i32 = 16;
const FLOOR: i32 = -120;

#[derive(Clone, Debug, Default)]
pub struct Rules {
    names: HashSet<Vec<u8>>,
    /// Folded path components below the root -> what to do there.
    paths: Vec<(Vec<Vec<u8>>, PathRule)>,
    /// Closed folders: whether there are any, and where there must be none.
    pub policy: Arc<Policy>,
    /// `policy.keep` below the root, folded.
    keep: Vec<Vec<Vec<u8>>>,
    pub hash: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathRule {
    Exclude,
    Bias(i8),
}

impl Rules {
    /// Rules that apply below `root` (without trailing separator).
    pub fn new(root: &str, ex: &Exclusions, high: &[String], low: &[String]) -> Rules {
        let mut r = Rules::default();
        for n in &ex.names {
            r.names.insert(text::fold(n.trim()).into_bytes());
        }
        r.names.remove(&Vec::new());
        // The last matching rule wins, so exclusions go last.
        let all = high.iter().map(|p| (p, PathRule::Bias(25)));
        let all = all.chain(low.iter().map(|p| (p, PathRule::Bias(-70))));
        for (p, rule) in all.chain(ex.paths.iter().map(|p| (p, PathRule::Exclude))) {
            if let Some(c) = components_below(root, p) {
                r.paths.push((c, rule));
            }
        }
        r.keep = high.iter().filter_map(|p| components_below(root, p)).collect();
        r.policy = Arc::new(Policy { on: ex.smart, keep: high.to_vec() });
        let mut names: Vec<_> = r.names.iter().collect();
        names.sort();
        let smart = if ex.smart { smart::VERSION } else { 0 };
        r.hash = checksum(2, format!("{names:?}{:?}{smart}", r.paths).as_bytes());
        r
    }

    /// Closed folders and program packages are wanted.
    pub fn smart(&self) -> bool {
        self.policy.on
    }

    /// The folder with these folded components below the root is never closed and no package: it is
    /// one the user cares about, or on the way to one.
    pub fn keeps(&self, comps: &[Vec<u8>]) -> bool {
        self.keep.iter().any(|k| k.starts_with(comps))
    }

    /// Whether [`Rules::keeps`] can ever say yes.
    pub fn has_kept(&self) -> bool {
        !self.keep.is_empty()
    }

    /// Whether a folder is closed: `beside` are the markers of the files next to it, `inside` those
    /// of the files in it. The caller asks [`Rules::keeps`] as well.
    pub fn closes(&self, name: &[u8], beside: Marks, inside: Marks) -> bool {
        self.smart()
            && (smart::closed_by_name(name)
                || smart::sibling_evidence(name) & beside != 0
                || inside & smart::OWN != 0)
    }

    /// Whether a file of this name is not indexed; `package`: its folder is part of a program package.
    pub fn leaves_out(&self, name: &[u8], package: bool) -> bool {
        self.smart() && (smart::is_compiled_file(name) || package && smart::is_runtime_file(name))
    }

    pub fn excludes_name(&self, folded: &[u8]) -> bool {
        self.names.contains(folded)
    }

    pub fn paths(&self) -> &[(Vec<Vec<u8>>, PathRule)] {
        &self.paths
    }

    /// Cheap pre-check before a full path comparison.
    pub fn may_match_leaf(&self, folded: &[u8]) -> bool {
        self.paths.iter().any(|(c, _)| c.last().is_some_and(|l| l == folded))
    }

    pub fn for_path(&self, comps: &[Vec<u8>]) -> Option<PathRule> {
        self.paths.iter().rev().find(|(c, _)| c == comps).map(|(_, r)| *r)
    }
}

/// Folded components of `path` below `root`; `None` when it is not below it. The root itself gives
/// an empty list. Only whole components match: `E:\Projects` is not below `E:\Proj`.
pub fn components_below(root: &str, path: &str) -> Option<Vec<Vec<u8>>> {
    let norm = |s: &str| text::fold(&s.replace('/', "\\")).trim_end_matches('\\').to_string();
    let (root, path) = (norm(root), norm(path));
    let rest = path.strip_prefix(&root)?;
    if !rest.is_empty() && !rest.starts_with('\\') {
        return None;
    }
    Some(rest.split('\\').filter(|c| !c.is_empty()).map(|c| c.as_bytes().to_vec()).collect())
}

/// Bias of a folder, given its parent's. `top` means directly below a drive root.
pub fn dir_bias(parent: i8, folded: &[u8], top: bool) -> i8 {
    let p = parent as i32;
    let step = match folded {
        b"windows" | b"$windows.~bt" | b"$windows.~ws" | b"windows.old" if top => -45,
        b"programdata" | b"recovery" | b"perflogs" | b"msocache" if top => -25,
        b"$recycle.bin" | b"system volume information" | b"$extend" => -120,
        b"node_modules" | b".git" | b".svn" | b".hg" | b"__pycache__" | b"site-packages" => -60,
        b"winsxs" | b"driverstore" | b"servicing" | b"softwaredistribution" | b"assembly" => -60,
        b"cache" | b"caches" | b".cache" | b"temp" | b"tmp" | b"code cache" | b"gpucache" => -50,
        b"package cache" | b"inetcache" | b"cachestorage" | b"service worker" | b"crashpad" => -50,
        b".cargo" | b".rustup" | b".nuget" | b".gradle" | b".m2" | b".npm" | b".vs" | b".idea" => -45,
        b".venv" | b"venv" | b"obj" | b"target" | b"debug" | b"release" | b"deps" => -25,
        b"appdata" => -20,
        // Deeper is slightly less likely, but only down to a point.
        _ if p > -16 => -1,
        _ => 0,
    };
    (p + step).max(FLOOR) as i8
}

/// Bias of a file, given its folder's.
pub fn file_bias(parent: i8, folded_ext: &[u8]) -> i8 {
    let step = match folded_ext {
        b"exe" | b"lnk" => 8,
        b"dll" | b"sys" | b"mui" | b"cat" | b"manifest" | b"pdb" | b"obj" | b"o" | b"pyc" | b"d" => -25,
        b"tmp" | b"rmeta" | b"rlib" | b"bin" | b"etl" | b"dat" | b"map" | b"nls" | b"inf" | b"pnf" => -15,
        _ => 0,
    };
    (parent as i32 + step).max(FLOOR) as i8
}

/// Adjustment that depends on the record's own flags.
pub fn flag_penalty(f: u8) -> i32 {
    let mut p = 0;
    if f & flags::HIDDEN != 0 {
        p += 400;
    }
    if f & flags::SYSTEM != 0 {
        p += 400;
    }
    p
}

/// Text after the last dot; empty for `name`, `name.` and `.name`.
pub fn ext_of(folded: &[u8]) -> &[u8] {
    match memchr::memrchr(b'.', folded) {
        Some(p) if p > 0 => &folded[p + 1..],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn components_respect_boundaries() {
        let c = |r, p| components_below(r, p).map(|v| v.len());
        assert_eq!(c("E:", r"e:\Projects\X"), Some(2));
        assert_eq!(c("E:", r"E:\"), Some(0));
        assert_eq!(c(r"E:\Proj", r"E:\Projects"), None);
        assert_eq!(c(r"\\nas\media", r"\\NAS\media/films/"), Some(1));
        assert_eq!(c("E:", r"F:\x"), None);
    }
    #[test]
    fn extensions() {
        assert_eq!(ext_of(b"a.tar.gz"), b"gz");
        assert_eq!(ext_of(b".gitignore"), b"");
        assert_eq!(ext_of(b"name."), b"");
        assert_eq!(ext_of(b"name"), b"");
    }
    #[test]
    fn noisy_places_sink() {
        let root = 0;
        let user = dir_bias(dir_bias(root, b"users", true), b"me", false);
        let nm = dir_bias(user, b"node_modules", false);
        assert!(nm < user - 40);
        assert!(dir_bias(i8::MIN, b"cache", false) >= FLOOR as i8);
        assert!(file_bias(user, b"exe") > file_bias(user, b"txt"));
    }
}
