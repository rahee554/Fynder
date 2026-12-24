//! Portable demonstration only; production partition engine is a planned task.
use std::collections::BTreeMap;
#[derive(Default)]
pub struct DemoIndex { drives: BTreeMap<char, Vec<String>> }
impl DemoIndex {
    pub fn insert(&mut self, drive: char, path: String) {
        self.drives.entry(drive.to_ascii_uppercase()).or_default().push(path);
    }
    pub fn search(&self, query: &str) -> Vec<String> {
        let q = query.trim();
        let b = q.as_bytes();
        let scope = if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' { Some(b[0].to_ascii_uppercase() as char) } else { None };
        let needle = if scope.is_some() { q[2..].trim_start_matches('\\').trim() } else { q }.to_lowercase();
        let matches = |paths: &Vec<String>| paths.iter().filter(|p| p.to_lowercase().contains(&needle)).cloned().collect::<Vec<_>>();
        match scope { Some(d) => self.drives.get(&d).map(matches).unwrap_or_default(), None => self.drives.values().flat_map(matches).collect() }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn scope_is_strict() {
        let mut i = DemoIndex::default();
        i.insert('C', "C:\\repo".into()); i.insert('E', "E:\\repo".into());
        assert_eq!(i.search("e: repo"), vec!["E:\\repo"]);
        assert_eq!(i.search("repo").len(), 2);
        assert!(i.search("F: repo").is_empty());
    }
}
