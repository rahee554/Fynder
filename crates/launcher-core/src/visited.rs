//! Rules for the folders the user stays in, which Fynder indexes in the background (docs/DECISIONS.md,
//! 2026-12-26). Pure functions over paths: the app asks Windows for the places and the attributes.
//! Owner: SF-32.

use crate::clean::{folded, is_absolute_path};
use crate::settings::{Exclusions, VisitedFolder};

/// Most folders kept in the list. The one with the oldest visit goes first.
pub const MAX_VISITED: usize = 16;
/// A folder that was visited again within this many seconds does not change the list.
const VISIT_GAP: i64 = 3600;

/// The places that are never indexed as a visited folder, as Windows names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places {
    pub profile: String,
    /// The folder that holds the profile folders, such as `C:\Users`.
    pub users: String,
    pub windows: String,
    pub program_files: Vec<String>,
    pub program_data: String,
}

impl Places {
    pub fn new(profile: &str, windows: &str, program_files: Vec<String>, program_data: &str) -> Places {
        let profile = normal(profile);
        let users = profile.rsplit_once('\\').map(|(parent, _)| parent.to_string()).unwrap_or_default();
        Places {
            profile,
            users,
            windows: normal(windows),
            program_files: program_files.iter().map(|p| normal(p)).collect(),
            program_data: normal(program_data),
        }
    }
}

/// A path without trailing separators, with surrounding spaces removed.
pub fn normal(path: &str) -> String {
    path.trim().trim_end_matches(['\\', '/']).to_string()
}

/// Equal to `folder` or inside it, ignoring case.
pub fn is_within(path: &str, folder: &str) -> bool {
    let (p, f) = (folded(&normal(path)), folded(&normal(folder)));
    !f.is_empty() && (p == f || (p.starts_with(&f) && p.as_bytes().get(f.len()) == Some(&b'\\')))
}

/// `C:` or `C:\`, which is never a visited folder.
fn is_drive_root(path: &str) -> bool {
    let n = normal(path);
    matches!(n.as_bytes(), [l, b':'] if l.is_ascii_alphabetic())
}

/// Names of folders that are never indexed whatever their place: the Recycle Bin, System Volume
/// Information, AppData and anything else that starts with `$`.
fn is_protected_name(name: &str) -> bool {
    let name = folded(name);
    name.starts_with('$') || name == "appdata" || name == "system volume information"
}

/// Why `path` must not be indexed as a visited folder, or `None` when it may be. `hidden_or_system`
/// is the attribute of the folder itself. Only what the exclusions leave out is never indexed.
pub fn refusal(
    path: &str,
    places: &Places,
    excluded: &Exclusions,
    hidden_or_system: bool,
) -> Option<&'static str> {
    if is_drive_root(path) {
        return Some("a drive");
    }
    if !is_absolute_path(path) || path.starts_with("\\\\") {
        return Some("not a folder on a local drive");
    }
    if folded(&normal(path)) == folded(&places.profile) {
        return Some("the profile folder");
    }
    if folded(&normal(path)) == folded(&places.users) {
        return Some("the Users folder");
    }
    if is_within(path, &places.windows) {
        return Some("the Windows folder");
    }
    if places.program_files.iter().any(|p| is_within(path, p)) {
        return Some("Program Files");
    }
    if is_within(path, &places.program_data) {
        return Some("ProgramData");
    }
    let normal_path = normal(path);
    let mut parts = normal_path.split('\\').skip(1);
    if parts.any(is_protected_name) {
        return Some("a system or application data folder");
    }
    if hidden_or_system {
        return Some("a hidden or system folder");
    }
    if excluded.paths.iter().any(|p| is_within(path, p)) {
        return Some("left out by the exclusions");
    }
    if normal_path.split('\\').skip(1).any(|part| excluded.names.iter().any(|n| folded(n) == folded(part))) {
        return Some("left out by the exclusions");
    }
    None
}

/// Puts a visit into the list. Returns whether the list changed.
///
/// A folder inside a known one adds nothing. A folder that holds known ones replaces them. A folder
/// that is already listed only moves its visit time when the last one is old enough.
pub fn visit(list: &mut Vec<VisitedFolder>, path: &str, at: i64) -> bool {
    let path = normal(path);
    if let Some(known) = list.iter_mut().find(|v| folded(&normal(&v.path)) == folded(&path)) {
        if at - known.last_visit < VISIT_GAP {
            return false;
        }
        known.last_visit = at;
        sort_newest_first(list);
        return true;
    }
    if list.iter().any(|v| is_within(&path, &v.path)) {
        return false;
    }
    list.retain(|v| !is_within(&v.path, &path));
    list.push(VisitedFolder { path, last_visit: at });
    sort_newest_first(list);
    list.truncate(MAX_VISITED);
    true
}

fn sort_newest_first(list: &mut [VisitedFolder]) {
    list.sort_by_key(|v| std::cmp::Reverse(v.last_visit));
}

/// Cleans a list read from a file: absolute paths only, no duplicates, no folder that lies inside
/// another listed one, the newest first and at most `MAX_VISITED`.
pub fn sanitize(list: &mut Vec<VisitedFolder>) {
    for v in list.iter_mut() {
        v.path = normal(&v.path);
    }
    list.retain(|v| is_absolute_path(&v.path) && !v.path.starts_with("\\\\") && !is_drive_root(&v.path));
    // Newest first, so that the newest spelling of a duplicate is the one kept.
    sort_newest_first(list);
    let mut seen = std::collections::HashSet::new();
    list.retain(|v| seen.insert(folded(&v.path)));
    let all: Vec<String> = list.iter().map(|v| v.path.clone()).collect();
    list.retain(|v| !all.iter().any(|other| folded(other) != folded(&v.path) && is_within(&v.path, other)));
    list.truncate(MAX_VISITED);
}

/// The listed folders that may be indexed now.
pub fn allowed(list: &[VisitedFolder], places: &Places, excluded: &Exclusions) -> Vec<String> {
    list.iter()
        .filter(|v| refusal(&v.path, places, excluded, false).is_none())
        .map(|v| v.path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Places {
        Places::new(
            r"C:\Users\me",
            r"C:\Windows",
            vec![r"C:\Program Files".into(), r"C:\Program Files (x86)".into()],
            r"C:\ProgramData",
        )
    }

    fn none() -> Exclusions {
        Exclusions { paths: vec![], names: vec![] }
    }

    fn v(path: &str, at: i64) -> VisitedFolder {
        VisitedFolder { path: path.into(), last_visit: at }
    }

    #[test]
    fn places_name_the_users_folder_and_the_profile() {
        let p = places();
        assert_eq!(p.users, r"C:\Users");
        assert_eq!(p.profile, r"C:\Users\me");
    }

    #[test]
    fn is_within_is_case_blind_and_separator_aware() {
        assert!(is_within(r"c:\users\me\projects\a", r"C:\Users\me"));
        assert!(is_within(r"C:\Users\me\", r"C:\Users\me"));
        assert!(is_within(r"C:\Users\me", r"C:\Users\me\"));
        assert!(!is_within(r"C:\Users\mer", r"C:\Users\me"), "a sibling with a longer name");
        assert!(!is_within(r"C:\Users", r"C:\Users\me"), "the parent is not inside");
        assert!(!is_within(r"C:\x", ""), "an empty folder contains nothing");
    }

    #[test]
    fn refuses_drives_roots_and_places_that_belong_to_windows_or_the_user_as_a_whole() {
        let p = places();
        let n = none();
        assert_eq!(refusal(r"C:\", &p, &n, false), Some("a drive"));
        assert_eq!(refusal(r"D:", &p, &n, false), Some("a drive"));
        assert_eq!(refusal(r"C:\Users\me", &p, &n, false), Some("the profile folder"));
        assert_eq!(refusal(r"C:\Users", &p, &n, false), Some("the Users folder"));
        assert_eq!(refusal(r"C:\Windows\System32", &p, &n, false), Some("the Windows folder"));
        assert_eq!(refusal(r"C:\Program Files\App", &p, &n, false), Some("Program Files"));
        assert_eq!(refusal(r"C:\Program Files (x86)", &p, &n, false), Some("Program Files"));
        assert_eq!(refusal(r"C:\ProgramData\x", &p, &n, false), Some("ProgramData"));
        assert_eq!(refusal(r"\\nas\share\x", &p, &n, false), Some("not a folder on a local drive"));
        assert_eq!(refusal(r"relative\x", &p, &n, false), Some("not a folder on a local drive"));
    }

    #[test]
    fn refuses_appdata_recycle_bin_and_system_volume_information_anywhere() {
        let p = places();
        let n = none();
        assert!(refusal(r"C:\Users\me\AppData\Local\x", &p, &n, false).is_some());
        assert!(refusal(r"D:\appdata", &p, &n, false).is_some());
        assert!(refusal(r"D:\$Recycle.Bin", &p, &n, false).is_some());
        assert!(refusal(r"D:\System Volume Information", &p, &n, false).is_some());
    }

    #[test]
    fn refuses_hidden_and_system_folders_and_what_the_exclusions_leave_out() {
        let p = places();
        assert_eq!(refusal(r"D:\Stuff", &p, &none(), true), Some("a hidden or system folder"));
        let by_path = Exclusions { paths: vec![r"D:\Private".into()], names: vec![] };
        assert_eq!(refusal(r"d:\private\notes", &p, &by_path, false), Some("left out by the exclusions"));
        let by_name = Exclusions { paths: vec![], names: vec!["node_modules".into()] };
        assert_eq!(
            refusal(r"D:\app\Node_Modules\x", &p, &by_name, false),
            Some("left out by the exclusions")
        );
    }

    #[test]
    fn allows_an_ordinary_folder_in_the_profile_or_on_another_drive() {
        let p = places();
        let n = none();
        assert_eq!(refusal(r"C:\Users\me\Projects\Rust", &p, &n, false), None);
        assert_eq!(refusal(r"D:\Work\2026", &p, &n, false), None);
    }

    #[test]
    fn a_folder_inside_a_known_one_adds_nothing() {
        let mut list = vec![v(r"D:\Work", 100)];
        assert!(!visit(&mut list, r"D:\Work\2026\May", 200));
        assert_eq!(list, vec![v(r"D:\Work", 100)]);
    }

    #[test]
    fn a_parent_replaces_the_children_it_contains() {
        let mut list = vec![v(r"D:\Work\a", 100), v(r"D:\Work\b", 50), v(r"D:\Other", 10)];
        assert!(visit(&mut list, r"D:\Work", 300));
        assert_eq!(list, vec![v(r"D:\Work", 300), v(r"D:\Other", 10)]);
    }

    #[test]
    fn a_listed_folder_moves_its_visit_only_after_an_hour() {
        let mut list = vec![v(r"D:\Work", 1000)];
        assert!(!visit(&mut list, r"d:\work\", 1000 + 60));
        assert_eq!(list[0].last_visit, 1000);
        assert!(visit(&mut list, r"D:\Work", 1000 + VISIT_GAP));
        assert_eq!(list[0].last_visit, 1000 + VISIT_GAP);
    }

    #[test]
    fn at_most_sixteen_and_the_longest_unvisited_goes_first() {
        let mut list = Vec::new();
        for i in 0..MAX_VISITED as i64 {
            assert!(visit(&mut list, &format!(r"D:\f{i:02}"), 1000 + i));
        }
        assert_eq!(list.len(), MAX_VISITED);
        assert!(visit(&mut list, r"D:\new", 5000));
        assert_eq!(list.len(), MAX_VISITED);
        assert!(!list.iter().any(|v| v.path == r"D:\f00"), "the oldest visit is gone");
        assert_eq!(list[0].path, r"D:\new", "the newest is first");
    }

    #[test]
    fn sanitize_drops_bad_entries_duplicates_children_and_extra_length() {
        let mut list = vec![
            v(r"d:\work\", 5),
            v(r"D:\Work", 9),
            v(r"D:\Work\inner", 8),
            v(r"relative", 7),
            v(r"\\nas\x", 6),
            v(r"E:\", 4),
            v(r"F:\Keep", 3),
        ];
        sanitize(&mut list);
        assert_eq!(list, vec![v(r"D:\Work", 9), v(r"F:\Keep", 3)]);
        let mut many: Vec<VisitedFolder> = (0..40).map(|i| v(&format!(r"D:\f{i}"), i)).collect();
        sanitize(&mut many);
        assert_eq!(many.len(), MAX_VISITED);
        assert_eq!(many[0].last_visit, 39);
    }

    #[test]
    fn allowed_keeps_only_what_may_be_indexed_now() {
        let list = vec![v(r"C:\Users\me", 3), v(r"D:\Work", 2), v(r"C:\Windows\Temp", 1)];
        assert_eq!(allowed(&list, &places(), &none()), vec![r"D:\Work".to_string()]);
    }
}
