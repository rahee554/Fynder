//! Baskets: items collected from several searches. The first one has no name and is gone when Fynder
//! closes; those with a name are kept in `baskets.json`. The files themselves stay where they are.
use crate::persist::{self, LoadNote, Raw};
use search_core::text::fold;
use search_core::StableId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;

/// Baskets with a name.
pub const MAX_NAMED: usize = 20;
/// Items of one basket: they are looked up one by one.
pub const MAX_ITEMS: usize = 5_000;
pub const MAX_NAME: usize = 40;
const MAX_FILE_BYTES: u64 = 64 << 20;
const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Basket {
    pub name: String,
    pub items: Vec<(StableId, String)>,
}

/// One is always the current one: there is where things are put.
#[derive(Clone, Debug, PartialEq)]
pub struct Baskets {
    /// The first is the one without a name.
    list: Vec<Basket>,
    current: usize,
    /// The file is there but could not be read. [`Baskets::save`] then does not replace it.
    unread: bool,
}

impl Default for Baskets {
    fn default() -> Self {
        Baskets { list: vec![Basket::default()], current: 0, unread: false }
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Stored {
    version: u32,
    current: usize,
    baskets: Vec<Basket>,
}

/// A name as it is kept: one line, without spaces around it.
fn tidy(name: &str) -> String {
    let line: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    line.trim().chars().take(MAX_NAME).collect::<String>().trim_end().to_string()
}

impl Baskets {
    pub fn load(path: &Path) -> (Baskets, LoadNote) {
        let mut all = Baskets::default();
        let note = match persist::read_object(path, MAX_FILE_BYTES) {
            Raw::Missing => LoadNote::Missing,
            Raw::Unreadable(reason) => {
                all.unread = true;
                LoadNote::Unreadable { reason }
            }
            Raw::Invalid(reason) => persist::corrupt(path, reason),
            Raw::Value(map) => match serde_json::from_value::<Stored>(Value::Object(map)) {
                Ok(stored) => {
                    for mut basket in stored.baskets.into_iter().take(MAX_NAMED) {
                        basket.name = tidy(&basket.name);
                        basket.items.truncate(MAX_ITEMS);
                        if all.free_name(&basket.name, None).is_ok() {
                            all.list.push(basket);
                        }
                    }
                    all.current = if stored.current < all.list.len() { stored.current } else { 0 };
                    LoadNote::Loaded { from_version: stored.version, migrated: false }
                }
                Err(e) => persist::corrupt(path, format!("baskets do not match the schema: {e}")),
            },
        };
        (all, note)
    }

    /// Writes the baskets that have a name.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if self.unread {
            return Err(io::Error::other("the file could not be read, so it is not replaced"));
        }
        let baskets = self.list[1..].to_vec();
        persist::save_json(path, &Stored { version: VERSION, current: self.current, baskets })
    }

    pub fn list(&self) -> &[Basket] {
        &self.list
    }

    pub fn current(&self) -> usize {
        self.current
    }

    pub fn here(&self) -> &Basket {
        &self.list[self.current]
    }

    fn free_name(&self, name: &str, except: Option<usize>) -> Result<(), &'static str> {
        if name.is_empty() {
            return Err("Type a name");
        }
        let taken = |(i, b): (usize, &Basket)| Some(i) != except && i > 0 && fold(&b.name) == fold(name);
        if self.list.iter().enumerate().any(taken) {
            return Err("There is a basket with this name already");
        }
        Ok(())
    }

    pub fn choose(&mut self, index: usize) {
        if index < self.list.len() {
            self.current = index;
        }
    }

    /// A new, empty basket, which becomes the current one.
    pub fn create(&mut self, name: &str) -> Result<(), &'static str> {
        let name = tidy(name);
        self.free_name(&name, None)?;
        if self.list.len() > MAX_NAMED {
            return Err("There are 20 baskets already. Delete one first");
        }
        self.list.push(Basket { name, items: Vec::new() });
        self.current = self.list.len() - 1;
        Ok(())
    }

    /// Names the current basket. What is in the one without a name moves to a new one with this name.
    pub fn name(&mut self, name: &str) -> Result<(), &'static str> {
        if self.current == 0 {
            let items = std::mem::take(&mut self.list[0].items);
            let made = self.create(name);
            let at = self.current;
            self.list[at].items = items;
            return made;
        }
        let name = tidy(name);
        self.free_name(&name, Some(self.current))?;
        self.list[self.current].name = name;
        Ok(())
    }

    /// Empties the current basket; one with a name goes away.
    pub fn discard(&mut self) {
        if self.current == 0 {
            self.list[0].items.clear();
        } else {
            self.list.remove(self.current);
            self.current = 0;
        }
    }

    /// Adds these to the current basket, or takes them out if all of them are in it. False: it is full.
    pub fn change(&mut self, items: &[(StableId, String)]) -> bool {
        let basket = &mut self.list[self.current].items;
        let inside: HashSet<StableId> = basket.iter().map(|(id, _)| *id).collect();
        if items.iter().all(|(id, _)| inside.contains(id)) {
            let out: HashSet<StableId> = items.iter().map(|(id, _)| *id).collect();
            basket.retain(|(id, _)| !out.contains(id));
            return true;
        }
        let new: Vec<_> = items.iter().filter(|(id, _)| !inside.contains(id)).cloned().collect();
        if basket.len() + new.len() > MAX_ITEMS {
            return false;
        }
        basket.extend(new);
        true
    }

    /// Items that were saved as a new file have a new id. True: something changed.
    pub fn new_ids(&mut self, ids: &HashMap<StableId, StableId>) -> bool {
        let mut changed = false;
        for (id, _) in self.list.iter_mut().flat_map(|b| &mut b.items) {
            if let Some(new) = ids.get(id) {
                (*id, changed) = (*new, true);
            }
        }
        changed
    }

    /// Items have another path now. The keys are folded. True: something changed.
    pub fn moved(&mut self, to: &HashMap<String, String>) -> bool {
        let mut changed = false;
        for (_, path) in self.list.iter_mut().flat_map(|b| &mut b.items) {
            if let Some(new) = to.get(&fold(path)) {
                (*path, changed) = (new.clone(), true);
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::testutil::TempDir;

    fn item(n: u64) -> (StableId, String) {
        (StableId { volume: 1, file: n }, format!("D:\\{n}.cdr"))
    }

    fn names(b: &Baskets) -> Vec<(&str, usize)> {
        b.list().iter().map(|b| (b.name.as_str(), b.items.len())).collect()
    }

    #[test]
    fn a_basket_gets_a_name_and_is_kept() {
        let dir = TempDir::new("baskets");
        let path = dir.file("baskets.json");
        assert_eq!(Baskets::load(&path).1, LoadNote::Missing);
        let mut b = Baskets::default();
        assert!(b.change(&[item(1), item(2)]));
        b.name("  For the\nprinter ").unwrap();
        assert_eq!((names(&b), b.current()), (vec![("", 0), ("For the printer", 2)], 1));
        assert!(b.create("for THE printer").is_err() && b.create(" ").is_err());
        b.create("Later").unwrap();
        assert!(b.change(&[item(1), item(3)]));
        b.choose(0);
        assert!(b.change(&[item(9)]));
        b.choose(2);
        b.save(&path).unwrap();
        let (again, note) = Baskets::load(&path);
        assert!(matches!(note, LoadNote::Loaded { .. }));
        assert_eq!(names(&again), [("", 0), ("For the printer", 2), ("Later", 2)], "without a name: gone");
        assert_eq!((again.current(), again.here().name.as_str()), (2, "Later"));
    }

    #[test]
    fn renaming_emptying_and_deleting() {
        let mut b = Baskets::default();
        assert!(b.change(&[item(1)]) && b.change(&[item(1), item(2)]));
        assert_eq!(b.here().items.len(), 2, "what is missing is added");
        assert!(b.change(&[item(2), item(1)]));
        assert!(b.here().items.is_empty(), "all inside: taken out");
        b.create("A").unwrap();
        b.create("B").unwrap();
        assert!(b.name("a").is_err());
        b.name("b").unwrap();
        assert_eq!(b.here().name, "b", "another case is another name for itself");
        b.discard();
        assert_eq!((names(&b), b.current()), (vec![("", 0), ("A", 0)], 0));
        assert!(b.name("a").is_err());
        assert_eq!(b.current(), 0, "nothing happened");
        for n in 0..MAX_NAMED - 1 {
            b.create(&format!("n{n}")).unwrap();
        }
        assert!(b.create("one more").is_err());
        let many: Vec<_> = (0..=MAX_ITEMS as u64).map(item).collect();
        assert!(!b.change(&many) && b.here().items.is_empty());
    }

    #[test]
    fn a_failed_name_keeps_what_was_collected() {
        let mut b = Baskets::default();
        b.create("A").unwrap();
        b.choose(0);
        assert!(b.change(&[item(1)]));
        assert!(b.name("a").is_err());
        assert_eq!((b.current(), b.here().items.len()), (0, 1));
    }

    #[test]
    fn every_basket_follows_what_was_moved() {
        let mut b = Baskets::default();
        b.create("A").unwrap();
        assert!(b.change(&[item(1), item(2)]));
        b.choose(0);
        assert!(b.change(&[item(1)]));
        assert!(b.moved(&HashMap::from([(fold(&item(1).1), "E:\\1.cdr".to_string())])));
        assert!(b.list().iter().all(|b| b.items[0].1 == "E:\\1.cdr"));
        let new = StableId { volume: 2, file: 7 };
        assert!(b.new_ids(&HashMap::from([(item(1).0, new)])));
        assert!(b.list().iter().all(|b| b.items[0].0 == new));
        assert!(!b.moved(&HashMap::new()));
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_file_is_never_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new("baskets-locked");
        let path = dir.file("baskets.json");
        let mut b = Baskets::default();
        b.create("Kept").unwrap();
        b.save(&path).unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let (mut unread, note) = Baskets::load(&path);
        assert!(matches!(note, LoadNote::Unreadable { .. }));
        drop(lock);
        unread.create("New").unwrap();
        assert!(unread.save(&path).is_err());
        assert_eq!(Baskets::load(&path).0.here().name, "Kept");
    }
}
