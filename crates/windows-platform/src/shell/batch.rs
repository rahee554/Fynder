//! Copying, moving and renaming several items so that it can be taken back: every step says what it really
//! did, and nothing here ever replaces a file.
use std::collections::{HashMap, HashSet};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
use windows::Win32::Storage::FileSystem::{GetLongPathNameW, MoveFileExW, MOVE_FILE_FLAGS};
use windows::Win32::UI::Shell::FOF_ALLOWUNDO;

use super::actions::{
    execute, file_operation, perform, shell_item, transfer, valid_name, verify, Action, ActionError, Outcome,
    Target,
};
use super::sink::{recorder, Log};
use super::{from_wide, wide, ComGuard};

/// An item that has another place or name now, or a copy of `from` at `to`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Size and time of a copied file, to see whether it was changed since.
    stamp: Option<(u64, SystemTime)>,
}

impl Change {
    pub fn new(from: PathBuf, to: PathBuf) -> Change {
        Change { from, to, stamp: None }
    }

    /// The copy is still there, and still what was copied.
    pub fn is_untouched_copy(&self) -> bool {
        there(&self.to) && (self.stamp.is_none() || self.stamp == stamp(&self.to))
    }

    /// The moved or renamed item is still there, and its old place is free.
    pub fn can_go_back(&self) -> bool {
        there(&self.to) && !there(&self.from) && self.from.parent().is_some_and(there)
    }
}

fn there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::symlink_metadata(path).ok().filter(|m| m.is_file())?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Of everything that was copied or moved: the targets that got a place of their own in `dir`. Left out is
/// what was there `before`, and what two targets went to: one replaced the other, or two folders became one.
fn really_new(
    log: Vec<(PathBuf, PathBuf)>,
    targets: &[Target],
    before: &HashSet<String>,
    dir: &Path,
) -> Vec<Change> {
    let asked: HashSet<String> = targets.iter().map(|t| fold(&t.path)).collect();
    let dir = fold(dir);
    // Windows need not report the second of two folders that become one.
    let mut folders: HashMap<String, (usize, bool)> = HashMap::new();
    for t in targets {
        let name = t.path.file_name().map(|n| fold(Path::new(n))).unwrap_or_default();
        let entry = folders.entry(name).or_default();
        entry.0 += 1;
        entry.1 |= t.is_dir != Some(false);
    }
    let direct: Vec<_> = log
        .into_iter()
        .filter(|(from, to)| to.parent().is_some_and(|p| fold(p) == dir) && asked.contains(&fold(from)))
        .collect();
    let mut times: HashMap<String, usize> = HashMap::new();
    for (_, to) in &direct {
        *times.entry(fold(to)).or_default() += 1;
    }
    let alone = |to: &Path| {
        let name = to.file_name().map(|n| fold(Path::new(n))).unwrap_or_default();
        times[&fold(to)] == 1
            && !before.contains(&fold(to))
            && !matches!(folders.get(&name), Some((2.., true)))
    };
    direct.into_iter().filter(|(_, to)| alone(to)).map(|(from, to)| Change::new(from, to)).collect()
}

/// For comparing paths. Windows compares names by simple case mapping; this may take a few more names for
/// equal, which only makes the functions here more careful.
fn fold(path: &Path) -> String {
    path.to_string_lossy().trim_end_matches('\\').to_lowercase()
}

/// The path with full names, as Windows reports it, where it was given with short ones (`C:\PROGRA~1`).
fn full_names(path: &Path) -> PathBuf {
    let given = wide(path);
    // The longest path Windows takes, so that one call is enough.
    let mut buffer = vec![0u16; 32768];
    // SAFETY: a NUL terminated string and a buffer that outlive the call.
    let len = unsafe { GetLongPathNameW(PCWSTR(given.as_ptr()), Some(&mut buffer)) } as usize;
    if len == 0 || len >= buffer.len() {
        return path.into();
    }
    from_wide(&buffer).into()
}

/// Copies or moves to `dir`, as `Action::CopyTo` and `Action::MoveTo` do. Also gives the items that are new
/// there, even if it was stopped half way. What was merged into a folder or replaced a file is not among them:
/// taking that back would take away more than was brought.
pub fn transfer_to(
    targets: &[Target],
    dir: &Path,
    moving: bool,
    owner: isize,
) -> (Result<Outcome, ActionError>, Vec<Change>) {
    let _com = ComGuard::new();
    let log = Log::default();
    let mut before = HashSet::new();
    let (mut targets, mut dir) = (targets.to_vec(), dir.to_path_buf());
    let result = (|| {
        if targets.is_empty() {
            return Err(ActionError::NoTargets);
        }
        for t in &mut targets {
            verify(t)?;
            t.path = full_names(&t.path);
        }
        if !verify(&Target::from(dir.clone()))? {
            return Err(ActionError::NotFound(dir.clone()));
        }
        dir = full_names(&dir);
        for entry in std::fs::read_dir(&dir)? {
            before.insert(fold(&entry?.path()));
        }
        let paths: Vec<PathBuf> = targets.iter().map(|t| t.path.clone()).collect();
        transfer(&paths, &dir, moving, owner, Some(&recorder(log.clone())))
    })();
    let log = std::mem::take(&mut *log.lock().unwrap_or_else(|e| e.into_inner()));
    let mut changes = really_new(log, &targets, &before, &dir);
    changes.retain(|c| there(&c.to) && !(moving && there(&c.from)));
    if !moving {
        for c in &mut changes {
            c.stamp = stamp(&c.to);
        }
    }
    match result {
        Ok(()) => (Ok(Outcome::Done), changes),
        Err(ActionError::Cancelled) => (Ok(Outcome::Cancelled), changes),
        Err(e) => (Err(e), changes),
    }
}

/// `\\?\C:\...`, for names longer than Windows takes otherwise.
fn long(path: &Path) -> Vec<u16> {
    let text = path.as_os_str();
    let given: Vec<u16> = text.encode_wide().collect();
    let slashes = [u16::from(b'\\'); 2];
    let prefix = match given.get(..2) {
        _ if given.iter().any(|&c| c == u16::from(b'/')) => "",
        Some(start) if start == slashes => match given.get(2) {
            Some(&c) if c == u16::from(b'?') || c == u16::from(b'.') => "",
            _ => {
                return wide(r"\\?\UNC")
                    .into_iter()
                    .take(7)
                    .chain(given[1..].iter().copied())
                    .chain([0])
                    .collect()
            }
        },
        _ => r"\\?\",
    };
    prefix.encode_utf16().chain(given).chain([0]).collect()
}

/// Gives an item another path in the same folder. Never replaces anything.
fn rename_one(from: &Path, to: &Path) -> Result<(), ActionError> {
    let (old, new) = (long(from), long(to));
    // SAFETY: NUL terminated strings that outlive the call. No flags: an existing file is an error.
    unsafe { MoveFileExW(PCWSTR(old.as_ptr()), PCWSTR(new.as_ptr()), MOVE_FILE_FLAGS(0)) }.map_err(|e| {
        if e.code() == ERROR_ALREADY_EXISTS.to_hresult() || e.code() == ERROR_FILE_EXISTS.to_hresult() {
            ActionError::Exists(to.into())
        } else {
            e.into()
        }
    })
}

/// A free name beside `path` for the moment in which two items swap names.
fn spare(path: &Path) -> Result<PathBuf, ActionError> {
    (0..1000)
        .map(|n| path.with_file_name(format!("~fynder-rename-{}-{n}", std::process::id())))
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .ok_or_else(|| ActionError::Refused("no free name for a moment".into()))
}

/// Gives every item its new name. Everything is looked at first, so that a name that is taken or not valid
/// stops it before anything changes. The items may take the names of each other. If one can not be renamed
/// after that, those before it keep their new names and are among the changes.
pub fn rename_many(items: &[(Target, String)]) -> (Result<(), ActionError>, Vec<Change>) {
    match plan(items) {
        Ok(todo) => carry_out(todo),
        Err(e) => (Err(e), Vec::new()),
    }
}

/// The items whose names really change.
fn plan(items: &[(Target, String)]) -> Result<Vec<Change>, ActionError> {
    let mut todo = Vec::new();
    let (mut old, mut new) = (HashSet::new(), HashSet::new());
    for (target, name) in items {
        valid_name(name)?;
        verify(target)?;
        if target.path.parent().is_none() {
            return Err(ActionError::Refused("a drive can not be renamed".into()));
        }
        let to = target.path.with_file_name(name);
        if !old.insert(fold(&target.path)) {
            return Err(ActionError::Refused(format!("{} is there twice", target.path.display())));
        }
        if !new.insert(fold(&to)) {
            return Err(ActionError::Refused(format!("two items would be called {name}")));
        }
        todo.push(Change::new(target.path.clone(), to));
    }
    // An item inside a folder that gets another name would not be found any more.
    for c in &todo {
        let above = c.from.ancestors().skip(1).map(fold).any(|p| old.contains(&p));
        if above {
            return Err(ActionError::Refused(format!(
                "{} is inside another selected folder",
                c.from.display()
            )));
        }
    }
    for c in &todo {
        if !old.contains(&fold(&c.to)) && std::fs::symlink_metadata(&c.to).is_ok() {
            return Err(ActionError::Exists(c.to.clone()));
        }
    }
    todo.retain(|c| c.from != c.to);
    Ok(todo)
}

fn carry_out(todo: Vec<Change>) -> (Result<(), ActionError>, Vec<Change>) {
    let mut done = Vec::new();
    // Which one still holds a name, by the name.
    let mut holds: HashMap<String, usize> =
        todo.iter().enumerate().map(|(i, c)| (fold(&c.from), i)).collect();
    // The one that waits under a spare name while the others move up.
    let mut open = vec![true; todo.len()];
    for start in 0..todo.len() {
        // Along the chain: whoever holds the wanted name goes first.
        let mut chain = Vec::new();
        let mut at = start;
        let mut circle = false;
        while open[at] {
            open[at] = false;
            chain.push(at);
            match holds.get(&fold(&todo[at].to)) {
                Some(&next) if next == at => break,
                // Back at the first one: the last wants the name of `start`.
                Some(&next) if next == start => {
                    circle = true;
                    break;
                }
                Some(&next) => at = next,
                None => break,
            }
        }
        let mut parked = None;
        if circle {
            let first = &todo[start];
            let moved = spare(&first.from).and_then(|p| rename_one(&first.from, &p).map(|()| p));
            match moved {
                Ok(p) => parked = Some(p),
                Err(e) => return (Err(e), done),
            }
        }
        for &i in chain.iter().rev() {
            let c = &todo[i];
            let from = if i == start { parked.as_deref().unwrap_or(&c.from) } else { &c.from };
            if let Err(e) = rename_one(from, &c.to) {
                let mut e = e;
                if let Some(p) = &parked {
                    // Not left under the spare name. Its own name may be taken by now.
                    if rename_one(p, &todo[start].from).is_err() {
                        done.push(Change::new(todo[start].from.clone(), p.clone()));
                        e = ActionError::Refused(format!("{e}. One item is called {} now", p.display()));
                    }
                }
                return (Err(e), done);
            }
            holds.remove(&fold(&c.from));
            done.push(c.clone());
        }
    }
    (Ok(()), done)
}

/// Items that were moved go back to where they were. What is not where it was left, or whose old place is
/// taken, stays: the number of those.
pub fn move_back(changes: &[Change], owner: isize) -> (Result<Outcome, ActionError>, usize) {
    let _com = ComGuard::new();
    let todo: Vec<&Change> = changes.iter().filter(|c| c.can_go_back()).collect();
    if todo.is_empty() {
        return (Ok(Outcome::Done), changes.len());
    }
    let result = (|| {
        let op = file_operation(owner)?;
        for c in &todo {
            let (Some(parent), Some(name)) = (c.from.parent(), c.from.file_name()) else { continue };
            let name = wide(name);
            // SAFETY: COM calls on live objects; the name is copied by the call.
            unsafe { op.MoveItem(&shell_item(&c.to)?, &shell_item(parent)?, PCWSTR(name.as_ptr()), None)? };
        }
        // SAFETY: as above.
        unsafe { op.SetOperationFlags(FOF_ALLOWUNDO)? };
        perform(&op)
    })();
    let back = todo.iter().filter(|c| there(&c.from) && !there(&c.to)).count();
    let result = match result {
        Ok(()) => Ok(Outcome::Done),
        Err(ActionError::Cancelled) => Ok(Outcome::Cancelled),
        Err(e) => Err(e),
    };
    (result, changes.len() - back)
}

/// Copies go to the Recycle Bin. The number of those that stay, because they are gone or were changed since.
pub fn recycle_copies(changes: &[Change], owner: isize) -> (Result<Outcome, ActionError>, usize) {
    let left: Vec<Target> =
        changes.iter().filter(|c| c.is_untouched_copy()).map(|c| Target::from(c.to.clone())).collect();
    let gone = changes.len() - left.len();
    if left.is_empty() {
        return (Ok(Outcome::Done), gone);
    }
    (execute(&Action::Recycle, &left, owner), gone)
}

/// The renamed items that can get their old name back: it is free, or another of them has it now.
pub fn names_to_go_back(changes: &[Change]) -> Vec<&Change> {
    let mut todo: Vec<&Change> = changes
        .iter()
        .filter(|c| there(&c.to) && c.from.file_name().is_some_and(|n| n.to_str().is_some()))
        .collect();
    // One that stays keeps its name, which another may be waiting for.
    loop {
        let leaving: HashSet<String> = todo.iter().map(|c| fold(&c.to)).collect();
        let count = todo.len();
        todo.retain(|c| leaving.contains(&fold(&c.from)) || !there(&c.from));
        if todo.len() == count {
            return todo;
        }
    }
}

/// Renamed items get their old names back. The number of those that keep the new one, because they are gone
/// or their old name is taken.
pub fn rename_back(changes: &[Change]) -> (Result<(), ActionError>, Vec<Change>, usize) {
    let todo = names_to_go_back(changes);
    let name = |c: &&Change| Some(c.from.file_name()?.to_str()?.to_string());
    let items: Vec<_> = todo.iter().filter_map(|c| Some((Target::from(c.to.clone()), name(c)?))).collect();
    let left = changes.len() - items.len();
    let (result, done) = rename_many(&items);
    (result, done, left)
}

#[cfg(test)]
mod tests {
    use super::super::testutil::TempDir;
    use super::*;
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;

    /// Files whose content is their first name.
    fn files(dir: &Path, names: &[&str]) {
        for n in names {
            std::fs::write(dir.join(n), n).expect("write");
        }
    }

    fn content(dir: &Path) -> Vec<(String, String)> {
        let mut all: Vec<_> = std::fs::read_dir(dir)
            .expect("read")
            .map(|e| e.expect("entry"))
            .map(|e| {
                let text = std::fs::read_to_string(e.path()).unwrap_or_else(|_| "folder".into());
                (e.file_name().to_string_lossy().into_owned(), text)
            })
            .collect();
        all.sort();
        all
    }

    fn pairs(dir: &Path, names: &[(&str, &str)]) -> Vec<(Target, String)> {
        names.iter().map(|(old, new)| (Target::from(dir.join(old)), new.to_string())).collect()
    }

    fn is(got: Vec<(String, String)>, want: &[(&str, &str)]) {
        let got: Vec<(&str, &str)> = got.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn items_take_the_names_of_each_other() {
        let dir = TempDir::new("swap");
        let d = dir.path();
        files(d, &["1", "2", "3", "4", "a", "b", "x"]);
        let all = [("1", "2"), ("2", "3"), ("3", "1"), ("4", "5"), ("a", "b"), ("b", "c"), ("x", "X")];
        let (result, done) = rename_many(&pairs(d, &all));
        result.expect("renamed");
        assert_eq!(done.len(), 7);
        let now = [("1", "3"), ("2", "1"), ("3", "2"), ("5", "4"), ("X", "x"), ("b", "a"), ("c", "b")];
        is(content(d), &now);
        let (result, _, left) = rename_back(&done);
        result.expect("renamed back");
        assert_eq!(left, 0);
        let before = ["1", "2", "3", "4", "a", "b", "x"].map(|n| (n, n));
        is(content(d), &before);
    }

    #[test]
    fn nothing_is_renamed_if_one_name_does_not_work() {
        let dir = TempDir::new("taken");
        let d = dir.path();
        files(d, &["a", "b", "other"]);
        std::fs::create_dir(d.join("dir")).expect("dir");
        files(&d.join("dir"), &["in"]);
        let before = content(d);
        for bad in [
            &[("a", "c"), ("b", "OTHER")][..],
            &[("a", "c"), ("b", "C")],
            &[("a", "c"), ("b", "b?")],
            &[("a", "c"), ("missing", "d")],
            &[("dir", "c"), ("dir\\in", "d")],
        ] {
            let (result, done) = rename_many(&pairs(d, bad));
            assert!(result.is_err() && done.is_empty(), "{bad:?}");
            assert_eq!(content(d), before, "{bad:?}");
        }
    }

    #[test]
    fn a_failure_half_way_leaves_no_spare_name() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new("locked");
        let d = dir.path();
        files(d, &["1", "2", "3"]);
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(d.join("3")).expect("held");
        let (result, done) = rename_many(&pairs(d, &[("1", "2"), ("2", "3"), ("3", "1")]));
        assert!(result.is_err() && done.is_empty());
        drop(held);
        is(content(d), &[("1", "1"), ("2", "2"), ("3", "3")]);
    }

    #[test]
    fn names_that_can_not_go_back_do_not_hold_up_the_others() {
        let dir = TempDir::new("partly");
        let d = dir.path();
        files(d, &["1", "2", "3", "a", "b"]);
        let (result, done) =
            rename_many(&pairs(d, &[("1", "2"), ("2", "3"), ("3", "4"), ("a", "c"), ("b", "e")]));
        result.expect("renamed");
        std::fs::remove_file(d.join("c")).expect("removed");
        files(d, &["1"]);
        let (result, back, left) = rename_back(&done);
        result.expect("the rest");
        // 1 is taken, so 2 stays, and with it 3 and 4 that wait for each other.
        assert_eq!((back.len(), left), (1, 4));
        is(content(d), &[("1", "1"), ("2", "1"), ("3", "2"), ("4", "3"), ("b", "b")]);
    }

    #[test]
    fn a_failed_way_back_can_be_tried_again() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new("again");
        let d = dir.path();
        files(d, &["a", "b", "case", "held"]);
        let (result, done) =
            rename_many(&pairs(d, &[("a", "b"), ("b", "a"), ("case", "CASE"), ("held", "HELD")]));
        result.expect("renamed");
        // Open without the right to rename it.
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(d.join("HELD")).expect("open");
        let (result, back, _) = rename_back(&done);
        result.expect_err("one is in use");
        let rest: Vec<Change> = done.into_iter().filter(|c| !back.iter().any(|b| b.from == c.to)).collect();
        assert_eq!(names_to_go_back(&rest).len(), rest.len(), "also with a name that another one has");
        drop(held);
        let (result, _, left) = rename_back(&rest);
        result.expect("renamed back");
        assert_eq!(left, 0);
        is(content(d), &[("a", "a"), ("b", "b"), ("case", "case"), ("held", "held")]);
    }

    #[test]
    fn two_items_of_one_name_are_not_taken_back() {
        let t = |p: &str, is_dir| Target::new(p, is_dir);
        let pair = |a: &str, b: &str| (PathBuf::from(a), PathBuf::from(b));
        let got = |log, targets: &[Target], before: &[&str]| -> Vec<String> {
            let before = before.iter().map(|p| fold(Path::new(p))).collect();
            let new = really_new(log, targets, &before, Path::new(r"C:\c"));
            new.iter().map(|c| c.to.display().to_string()).collect()
        };
        let files = [t(r"C:\a\x.txt", false), t(r"C:\b\X.txt", false), t(r"C:\b\y", false)];
        let replaced = vec![
            pair(r"C:\a\x.txt", r"C:\c\x.txt"),
            pair(r"C:\b\X.txt", r"C:\c\x.txt"),
            pair(r"C:\b\y", r"C:\c\y"),
        ];
        assert_eq!(got(replaced.clone(), &files, &[]), [r"C:\c\y"]);
        assert!(got(replaced, &files, &[r"c:\C\Y"]).is_empty(), "was there before");
        let both = vec![pair(r"C:\a\x.txt", r"C:\c\x.txt"), pair(r"C:\b\X.txt", r"C:\c\X (2).txt")];
        assert_eq!(got(both, &files, &[]).len(), 2, "both were kept");
        let folders = [t(r"C:\a\d", true), t(r"C:\b\d", true)];
        let merged = vec![pair(r"C:\a\d", r"C:\c\d"), pair(r"C:\b\d\in", r"C:\c\d\in")];
        assert!(got(merged, &folders, &[]).is_empty(), "also if only one is reported");
    }

    #[test]
    fn long_paths() {
        let text = |p: &str| String::from_utf16_lossy(&long(Path::new(p)));
        assert_eq!(text(r"C:\a"), "\\\\?\\C:\\a\0");
        assert_eq!(text(r"\\nas\share\a"), "\\\\?\\UNC\\nas\\share\\a\0");
        assert_eq!(text(r"\\?\C:\a"), "\\\\?\\C:\\a\0");
    }

    #[test]
    fn a_move_goes_back() {
        let dir = TempDir::new("back");
        let d = full_names(dir.path());
        let (from, to) = (d.join("from"), d.join("to"));
        std::fs::create_dir_all(from.join("sub")).expect("dirs");
        std::fs::create_dir(&to).expect("dir");
        files(&from, &["a", "b"]);
        files(&from.join("sub"), &["in"]);
        let targets = ["a", "b", "sub"].map(|n| Target::from(from.join(n)));
        let (result, changes) = transfer_to(&targets, &to, true, 0);
        assert_eq!(result.expect("moved"), Outcome::Done);
        let mut names: Vec<_> = changes.iter().map(|c| (c.from.clone(), c.to.clone())).collect();
        names.sort();
        assert_eq!(names, ["a", "b", "sub"].map(|n| (from.join(n), to.join(n))), "not what is in the folder");
        // Its old place is taken: this one stays where it is.
        files(&from, &["b"]);
        std::fs::write(to.join("b"), "moved").expect("write");
        let (result, stayed) = move_back(&changes, 0);
        assert_eq!((result.expect("back"), stayed), (Outcome::Done, 1));
        is(content(&from), &[("a", "a"), ("b", "b"), ("sub", "folder")]);
        is(content(&to), &[("b", "moved")]);
        assert!(from.join("sub").join("in").is_file());
    }

    /// The same path with short names, on drives where Windows makes them.
    fn short_names(path: &Path) -> PathBuf {
        let given = wide(path);
        let mut buffer = vec![0u16; 1024];
        // SAFETY: a NUL terminated string and a buffer that outlive the call.
        let len = unsafe { GetShortPathNameW(PCWSTR(given.as_ptr()), Some(&mut buffer)) } as usize;
        assert!(len > 0 && len < buffer.len());
        from_wide(&buffer).into()
    }

    #[test]
    fn short_names_can_be_taken_back_too() {
        let dir = TempDir::new("short names");
        let d = full_names(dir.path());
        let (from, to) = (d.join("the first folder"), d.join("the second folder"));
        std::fs::create_dir(&from).expect("dir");
        std::fs::create_dir(&to).expect("dir");
        files(&from, &["a long file name.txt"]);
        let file = from.join("a long file name.txt");
        let (short, short_to) = (short_names(&file), short_names(&to));
        eprintln!("{} to {}", short.display(), short_to.display());
        assert_eq!((full_names(&short), full_names(&short_to)), (file.clone(), to.clone()));
        assert_eq!(full_names(&d.join("missing")), d.join("missing"));
        for moving in [false, true] {
            let (result, changes) = transfer_to(&[Target::from(short.clone())], &short_to, moving, 0);
            assert_eq!(result.expect("done"), Outcome::Done);
            let got: Vec<_> = changes.iter().map(|c| (c.from.clone(), c.to.clone())).collect();
            assert_eq!(got, [(file.clone(), to.join("a long file name.txt"))]);
            std::fs::remove_file(to.join("a long file name.txt")).expect("removed");
        }
    }

    #[test]
    fn a_copy_knows_what_is_new() {
        let dir = TempDir::new("copies");
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        std::fs::create_dir(&from).expect("dir");
        std::fs::create_dir(&to).expect("dir");
        files(&from, &["a", "b"]);
        let targets = ["a", "b"].map(|n| Target::from(from.join(n)));
        let (result, changes) = transfer_to(&targets, &to, false, 0);
        assert_eq!((result.expect("copied"), changes.len()), (Outcome::Done, 2));
        assert!(from.join("a").is_file() && to.join("a").is_file());
        assert!(changes.iter().all(Change::is_untouched_copy));
        std::fs::write(to.join("a"), "changed since").expect("write");
        assert!(!changes.iter().all(Change::is_untouched_copy));
        // Both are gone: nothing is touched, also not the originals.
        std::fs::remove_file(to.join("a")).expect("removed");
        std::fs::remove_file(to.join("b")).expect("removed");
        let (result, gone) = recycle_copies(&changes, 0);
        assert_eq!((result.expect("nothing to do"), gone), (Outcome::Done, 2));
        is(content(&from), &[("a", "a"), ("b", "b")]);
        let missing = [Target::from(from.join("c"))];
        let (result, changes) = transfer_to(&missing, &to, false, 0);
        assert!(result.is_err() && changes.is_empty());
    }
}
