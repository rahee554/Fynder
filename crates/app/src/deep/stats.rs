//! What a list of files is made of: by type and by folder, for the chart beside it.
use index_engine::Ranked;
use search_core::{text, CancelToken};
use std::cmp::Reverse;
use std::collections::HashMap;

use crate::core::Core;
use crate::format;

const TYPES: usize = 9;
const FOLDERS: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bar {
    pub label: String,
    pub count: usize,
    pub size: u64,
    /// What a click does: the words of a type, or a folder. Empty: nothing.
    pub narrow: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub files: usize,
    pub folders: usize,
    pub size: u64,
    pub types: Vec<Bar>,
    pub places: Vec<Bar>,
}

#[derive(Default)]
struct Sum {
    label: String,
    count: usize,
    size: u64,
}

/// The path of the folder directly below `base` that `path` lies in; `None` for what is in `base` itself.
/// Without a base: the drive.
fn below<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    let from = base.trim_end_matches('\\').len();
    if from == 0 {
        return path.get(..3).filter(|d| d.ends_with('\\'));
    }
    let rest = path.get(from + 1..)?;
    let end = rest.find('\\')?;
    path.get(..from + 1 + end)
}

/// `base`: the folder or drive the search is limited to, or nothing.
pub fn of(core: &Core, hits: &[Ranked], base: &str, cancel: &CancelToken) -> Option<Stats> {
    let mut add = Adder::default();
    for r in hits {
        if cancel.is_cancelled() {
            return None;
        }
        if let Some(hit) = core.engine.resolve(r.record) {
            add.one(&hit.path, hit.name(), hit.is_dir(), hit.size.unwrap_or(0), base);
        }
    }
    Some(add.finish())
}

#[derive(Default)]
struct Adder {
    stats: Stats,
    types: HashMap<String, Sum>,
    places: HashMap<String, Sum>,
}

impl Adder {
    fn one(&mut self, path: &str, name: &str, is_dir: bool, size: u64, base: &str) {
        if is_dir {
            self.stats.folders += 1;
            return;
        }
        self.stats.files += 1;
        self.stats.size += size;
        let ext = name.rsplit_once('.').filter(|(stem, ext)| !stem.is_empty() && is_ext(ext)).map(|p| p.1);
        let ext = ext.map(text::fold).unwrap_or_default();
        let sum = self.types.entry(ext).or_default();
        (sum.count, sum.size) = (sum.count + 1, sum.size + size);
        let place = below(path, base).unwrap_or_default();
        let sum = match self.places.get_mut(place) {
            Some(sum) => sum,
            None => self.places.entry(place.to_string()).or_default(),
        };
        if sum.label.is_empty() && !place.is_empty() {
            sum.label = format::folder_name(place).to_string();
        }
        (sum.count, sum.size) = (sum.count + 1, sum.size + size);
    }

    fn finish(self) -> Stats {
        let types = top(self.types, TYPES, |ext, _| match ext {
            "" => ("No extension".into(), String::new()),
            ext => (ext.to_uppercase(), format!("*.{ext}")),
        });
        let places = top(self.places, FOLDERS, |path, sum| match path {
            "" => ("Not in a folder".into(), String::new()),
            path => (sum.label.clone(), path.trim_end_matches('\\').to_string()),
        });
        Stats { types, places, ..self.stats }
    }
}

/// Not `v2 final` of `report.v2 final`.
fn is_ext(ext: &str) -> bool {
    (1..=12).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The largest ones, and the others together.
fn top(all: HashMap<String, Sum>, max: usize, name: impl Fn(&str, &Sum) -> (String, String)) -> Vec<Bar> {
    let mut all: Vec<(String, Sum)> = all.into_iter().collect();
    all.sort_by(|a, b| {
        (Reverse(a.1.size), Reverse(a.1.count), &a.0).cmp(&(Reverse(b.1.size), Reverse(b.1.count), &b.0))
    });
    // One more row says as much as "1 more".
    let keep = if all.len() == max + 1 { max + 1 } else { max };
    let rest = all.split_off(keep.min(all.len()));
    let mut out: Vec<Bar> = all
        .iter()
        .map(|(key, sum)| {
            let (label, narrow) = name(key, sum);
            Bar { label, count: sum.count, size: sum.size, narrow }
        })
        .collect();
    if !rest.is_empty() {
        out.push(Bar {
            label: format!("{} more", format::count(rest.len())),
            count: rest.iter().map(|r| r.1.count).sum(),
            size: rest.iter().map(|r| r.1.size).sum(),
            narrow: String::new(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_added_up_by_type_and_folder() {
        let mut a = Adder::default();
        for (path, size) in [
            (r"D:\Work\a.pdf", 10),
            (r"D:\Work\B.PDF", 20),
            (r"D:\Work\Acme\deep\c.cdr", 100),
            (r"D:\Work\Acme\README", 1),
            (r"D:\Work\x\report.v2 final", 5),
        ] {
            a.one(path, path.rsplit('\\').next().unwrap_or(""), false, size, r"D:\Work");
        }
        a.one(r"D:\Work\Acme", "Acme", true, 0, r"D:\Work");
        let s = a.finish();
        assert_eq!((s.files, s.folders, s.size), (5, 1, 136));
        let short = |bars: &[Bar]| -> Vec<(String, usize, u64, String)> {
            bars.iter().map(|b| (b.label.clone(), b.count, b.size, b.narrow.clone())).collect()
        };
        assert_eq!(
            short(&s.types),
            [
                ("CDR".into(), 1, 100, "*.cdr".into()),
                ("PDF".into(), 2, 30, "*.pdf".into()),
                ("No extension".into(), 2, 6, String::new()),
            ]
        );
        assert_eq!(
            short(&s.places),
            [
                ("Acme".into(), 2, 101, r"D:\Work\Acme".into()),
                ("Not in a folder".into(), 2, 30, String::new()),
                ("x".into(), 1, 5, r"D:\Work\x".into()),
            ]
        );
    }

    #[test]
    fn places_below_a_drive_and_everywhere() {
        assert_eq!(below(r"D:\Work\a.pdf", "D:"), Some(r"D:\Work"));
        assert_eq!(below(r"D:\a.pdf", "D:"), None);
        assert_eq!(below(r"D:\Work\a.pdf", ""), Some(r"D:\"));
        assert_eq!(below(r"D:\Work\a.pdf", r"D:\Work\"), None);
    }

    #[test]
    fn small_ones_are_put_together() {
        let all: HashMap<String, Sum> = (0..14u64)
            .map(|i| (format!("e{i}"), Sum { label: String::new(), count: 1, size: 100 - i }))
            .collect();
        let bars = top(all, 9, |k, _| (k.to_string(), k.to_string()));
        assert_eq!((bars.len(), bars[0].label.as_str()), (10, "e0"));
        assert_eq!((bars[9].label.as_str(), bars[9].count), ("5 more", 5));
    }
}
