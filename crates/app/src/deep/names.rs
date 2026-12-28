//! New names for several items at once: what they would be, and what is wrong with them. No window and no
//! disk: whether a name is taken there is looked at when the items are renamed.
use search_core::text;
use std::collections::HashMap;
use windows_platform::shell::actions::is_valid_name;

/// More at once are refused: the list with the new names has to be looked through.
pub const MAX: usize = 1_000;

#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// Every place with this text, in any letter case.
    Replace { find: String, with: String },
    /// One name for all with a number, at `#` or at the end. `###` gives 001.
    Number { name: String, start: usize },
    /// 0: lower case, 1: UPPER CASE, 2: Every Word
    Case(i32),
}

pub struct Old<'a> {
    pub folder: &'a str,
    pub name: &'a str,
    pub is_dir: bool,
}

#[derive(Debug, PartialEq)]
pub struct New {
    pub name: String,
    pub problem: Option<&'static str>,
}

/// `report.final.pdf` gives `report.final`; folders and dot files have no extension.
pub fn stem_end(name: &str, is_dir: bool) -> usize {
    match name.rfind('.') {
        Some(i) if i > 0 && !is_dir => i,
        _ => name.len(),
    }
}

/// Every `find` in `name`. Compared letter by letter, so that places in the name stay right for letters
/// that get longer in lower case.
fn replace(name: &str, find: &str, with: &str) -> String {
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let find: Vec<char> = find.chars().collect();
    let name: Vec<char> = name.chars().collect();
    if find.is_empty() {
        return name.into_iter().collect();
    }
    let mut out = String::new();
    let mut at = 0;
    while at < name.len() {
        let here = name.get(at..at + find.len());
        if here.is_some_and(|h| h.iter().zip(&find).all(|(a, b)| same(*a, *b))) {
            out.push_str(with);
            at += find.len();
        } else {
            out.push(name[at]);
            at += 1;
        }
    }
    out
}

fn numbered(name: &str, number: usize) -> String {
    let Some(from) = name.find('#') else {
        return if name.is_empty() { number.to_string() } else { format!("{name} {number}") };
    };
    let digits = name[from..].chars().take_while(|c| *c == '#').count();
    format!("{}{number:0digits$}{}", &name[..from], &name[from + digits..])
}

fn cased(stem: &str, case: i32) -> String {
    match case {
        0 => stem.to_lowercase(),
        1 => stem.to_uppercase(),
        _ => {
            let mut inside = false;
            let mut out = String::new();
            for c in stem.chars() {
                if inside {
                    out.extend(c.to_lowercase());
                } else {
                    out.extend(c.to_uppercase());
                }
                // `don't` is one word.
                inside = c.is_alphanumeric() || (inside && matches!(c, '\'' | '’'));
            }
            out
        }
    }
}

/// The new names in the order of `items`. The extension of a file always stays.
pub fn plan(items: &[Old], how: &How) -> Vec<New> {
    let mut news: Vec<New> = Vec::with_capacity(items.len());
    for (i, old) in items.iter().enumerate() {
        let (stem, extension) = old.name.split_at(stem_end(old.name, old.is_dir));
        let stem = match how {
            How::Replace { find, with } => replace(stem, find, with),
            How::Number { name, start } => numbered(name.trim(), start.saturating_add(i)),
            How::Case(case) => cased(stem, *case),
        };
        let name = format!("{stem}{extension}");
        let problem = if stem.is_empty() {
            Some("Nothing would be left of the name")
        } else if !is_valid_name(&name) {
            Some("Windows does not allow this name")
        } else {
            None
        };
        news.push(New { name, problem });
    }
    let mut same: HashMap<(String, String), usize> = HashMap::new();
    let key = |old: &Old, new: &New| (text::fold(old.folder), text::fold(&new.name));
    for (old, new) in items.iter().zip(&news) {
        *same.entry(key(old, new)).or_default() += 1;
    }
    for (old, new) in items.iter().zip(&mut news) {
        if new.problem.is_none() && same[&key(old, new)] > 1 {
            new.problem = Some("Another item would have the same name");
        }
    }
    news
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(items: &[&str], how: How) -> Vec<String> {
        let old: Vec<Old> = items.iter().map(|name| Old { folder: "D:\\x", name, is_dir: false }).collect();
        plan(&old, &how).into_iter().map(|n| n.name).collect()
    }

    #[test]
    fn text_is_replaced_but_not_in_the_extension() {
        let how = |find: &str, with: &str| How::Replace { find: find.into(), with: with.into() };
        assert_eq!(names(&["IMG_1.jpg", "img-img.IMG"], how("img", "Trip")), ["Trip_1.jpg", "Trip-Trip.IMG"]);
        assert_eq!(names(&["a.b.txt", ".git"], how(".", "-")), ["a-b.txt", "-git"]);
        assert_eq!(names(&["a.txt"], how("", "x")), ["a.txt"], "nothing to look for");
        assert_eq!(names(&["İstanbul ÄÖ.txt"], how("äö", "y")), ["İstanbul y.txt"]);
        assert_eq!(names(&["aaa.txt"], how("aa", "b")), ["ba.txt"]);
    }

    #[test]
    fn numbers() {
        let how = |name: &str, start| How::Number { name: name.into(), start };
        assert_eq!(names(&["x.jpg", "y.png"], how("Trip", 1)), ["Trip 1.jpg", "Trip 2.png"]);
        assert_eq!(names(&["x.jpg", "y"], how("Trip ### b", 9)), ["Trip 009 b.jpg", "Trip 010 b"]);
        assert_eq!(names(&["x.jpg"], how(" ", 7)), ["7.jpg"]);
        assert_eq!(names(&["x"], how("#", 1234)), ["1234"]);
    }

    #[test]
    fn letter_case() {
        assert_eq!(names(&["my OLD file.TXT"], How::Case(0)), ["my old file.TXT"]);
        assert_eq!(names(&["my old file.txt"], How::Case(1)), ["MY OLD FILE.txt"]);
        assert_eq!(names(&["don't STOP_me-1st.txt"], How::Case(2)), ["Don't Stop_Me-1st.txt"]);
    }

    #[test]
    fn problems_are_named() {
        let old = |folder, name, is_dir| Old { folder, name, is_dir };
        let items = [
            old("D:\\a", "one.txt", false),
            old("d:\\A", "ONE 2.txt", false),
            old("D:\\b", "one.txt", false),
            old("D:\\b", "v1.2", true),
        ];
        let found = plan(&items, &How::Replace { find: " 2".into(), with: String::new() });
        let bad: Vec<bool> = found.iter().map(|n| n.problem.is_some()).collect();
        assert_eq!(bad, [true, true, false, false], "only in the same folder");
        assert_eq!(found[3].name, "v1.2");
        let odd = plan(&items, &How::Replace { find: "one".into(), with: "?".into() });
        assert_eq!(odd[0].problem, Some("Windows does not allow this name"));
        let empty = plan(&items[..1], &How::Replace { find: "one".into(), with: String::new() });
        assert!(empty[0].problem.is_some(), "only the extension would be left");
    }
}
