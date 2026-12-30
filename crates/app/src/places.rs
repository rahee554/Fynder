//! The list behind Ctrl+B: favorite folders, drives and recent folders.
use index_engine::VolumeInfo;
use parking_lot::{Condvar, Mutex};
use search_core::matcher;
use search_core::query::{Term, TermKind};
use search_core::text::fold;
use search_core::usage::UsageEntry;
use search_core::Hit;
use std::cmp::Reverse;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows_platform::fs::volumes::{free_space, is_fixed_drive};
use windows_platform::sys;

use crate::app::on_ui;
use crate::core::{Core, Mounted};
use crate::format;
use crate::item::{Item, Kind, APP_VOLUME};
use crate::search::{Message, Request};

/// What the list is called, in place of a folder name.
pub const TITLE: &str = "Places";
pub const FAVORITES: &str = "Favorites";
const DRIVES: &str = "Drives";
const RECENT: &str = "Recent folders";
const MAX_RECENT: usize = 8;
const MAX_FAVORITES: usize = 50;
/// In characters.
const MAX_LABEL: usize = 24;

// ---- free space -------------------------------------------------------------------------------

/// Free and total bytes.
type Space = (u64, u64);

/// A disk that sleeps or a server that is gone takes many seconds to answer. So every drive is asked on
/// a thread of its own, and never twice at the same time.
struct Meter {
    /// Drives without an answer yet, and whether the list waits a moment for them.
    asking: Vec<(String, bool)>,
    known: Vec<(String, Space)>,
    until: Option<Instant>,
}

static METER: Mutex<Meter> = Mutex::new(Meter { asking: Vec::new(), known: Vec::new(), until: None });
static ANSWERED: Condvar = Condvar::new();
/// Most drives answer within a millisecond; the others are filled in later.
const PATIENCE: Duration = Duration::from_millis(100);

/// Asks all drives for their free space. The list that is on screen follows when one answers late.
/// Folders to look in, beside the drives.
const LOOK_IN: usize = 8;

pub fn measure(core: &Core) {
    measure_these(core, drives(core));
}

fn measure_these(core: &Core, drives: Vec<Mounted>) {
    for drive in drives {
        let root = drive.info.root;
        {
            let mut m = METER.lock();
            m.until = Some(Instant::now() + PATIENCE);
            if m.asking.iter().any(|(r, _)| *r == root) {
                continue;
            }
            m.asking.push((root.clone(), !drive.info.network));
        }
        let name = root.clone();
        let started = core.try_run("free space", move || {
            let space = free_space(&root);
            let late = {
                let mut m = METER.lock();
                let waited = m.asking.iter().any(|(r, wait)| *r == root && *wait);
                m.asking.retain(|(r, _)| *r != root);
                m.known.retain(|(r, _)| *r != root);
                m.known.extend(space.map(|s| (root, s)));
                !waited || m.until.is_some_and(|t| Instant::now() >= t)
            };
            ANSWERED.notify_all();
            if late {
                on_ui(|app| app.places_changed());
            }
        });
        if !started {
            METER.lock().asking.retain(|(r, _)| *r != name);
        }
    }
}

fn known_space() -> Vec<(String, Space)> {
    let mut m = METER.lock();
    while let Some(until) = m.until.filter(|_| m.asking.iter().any(|(_, wait)| *wait)) {
        if ANSWERED.wait_until(&mut m, until).timed_out() {
            break;
        }
    }
    m.known.clone()
}

// ---- drives -----------------------------------------------------------------------------------

/// The drives that are there now, one for each letter.
fn drives(core: &Core) -> Vec<Mounted> {
    let offline = core.offline_slots();
    let gone = |m: &Mounted| m.slot.is_some_and(|s| offline.contains(&s));
    let mut found: Vec<Mounted> = core.volumes();
    found.retain(|m| m.info.is_drive() && is_there(sys::drive_mask(), &m.info.root));
    // Two sticks may have had the same letter: the one that answers counts, else the later one.
    found.reverse();
    found.sort_by_key(|m| (m.info.root.to_uppercase(), gone(m)));
    found.dedup_by(|a, b| a.info.root.eq_ignore_ascii_case(&b.info.root));
    // A locked disk opens the question for its key; an empty card reader is only in the way.
    let locked = unknown(sys::drive_mask(), &found).into_iter().filter(|root| is_fixed_drive(root));
    found.extend(locked.map(unread).collect::<Vec<_>>());
    found.sort_by_key(|m| m.info.root.to_uppercase());
    found
}

/// Where deep search can look: everywhere, the user's folders, the favorite ones, the drives.
pub fn to_look_in(core: &Core) -> Vec<(String, Option<String>)> {
    use windows_platform::sys::KnownFolder;
    let own = [KnownFolder::Downloads, KnownFolder::Desktop, KnownFolder::Documents];
    let mut folders: Vec<String> = own.into_iter().filter_map(sys::known_folder).collect();
    let favorites = core.with_history(|h| {
        let paths = h.usage.favorites().into_iter().map(|f| f.path.to_string());
        paths.collect::<Vec<_>>()
    });
    for path in favorites {
        let is_folder = core.engine.lookup(&path).is_some_and(|hit| hit.is_dir());
        if is_folder && !is_drive_path(&path) && !folders.iter().any(|f| f.eq_ignore_ascii_case(&path)) {
            folders.push(path);
        }
    }
    folders.truncate(LOOK_IN);
    let drives = drives(core).into_iter().filter(|d| d.slot.is_some());
    let drives = drives.map(|d| (drive_item(&d, None).name, Some(d.info.root)));
    let folders = folders.into_iter().map(|f| (format::folder_name(&f).to_string(), Some(f)));
    std::iter::once(("Everywhere".to_string(), None)).chain(folders).chain(drives).collect()
}

/// Letters (`X:`) in use that none of these volumes has.
pub fn unknown(mask: u32, volumes: &[Mounted]) -> Vec<String> {
    let used = |root: &String| volumes.iter().any(|m| m.info.root.eq_ignore_ascii_case(root));
    let letters = ('A'..='Z').map(|l| format!("{l}:")).filter(|root| is_there(mask, root));
    letters.filter(|root| !used(root)).collect()
}

/// A drive that Windows has a letter for but can not read.
fn unread(root: String) -> Mounted {
    let info = VolumeInfo {
        key: 0,
        root_id: 0,
        root,
        label: String::new(),
        file_system: String::new(),
        removable: false,
        network: false,
    };
    Mounted { info, slot: None, extra: false }
}

fn is_there(mask: u32, root: &str) -> bool {
    root.bytes()
        .next()
        .is_some_and(|l| l.is_ascii_alphabetic() && mask & (1 << (l.to_ascii_uppercase() - b'A')) != 0)
}

fn drive_item(drive: &Mounted, space: Option<Space>) -> Item {
    let info = &drive.info;
    let label = match info.label.as_str() {
        "" if info.network => "Network drive",
        "" if info.removable => "Removable drive",
        "" => "Local disk",
        label => label,
    };
    // The letter behind it has to stay visible in the narrow bar.
    let short = label.char_indices().nth(MAX_LABEL).map(|(end, _)| format!("{}…", label[..end].trim_end()));
    let label = short.as_deref().unwrap_or(label);
    let detail = match space {
        Some((free, total)) => format!("{} free of {}", format::size(free), format::size(total)),
        None => String::new(),
    };
    let path = PathBuf::from(format!("{}\\", info.root));
    Item::new(Kind::Path { path, id: None, is_dir: true }, format!("{label} ({})", info.root), detail)
}

/// The drive with this letter as a result: its name and how much is free.
pub fn drive_row(core: &Core, letter: char) -> Option<Item> {
    let root = format!("{letter}:");
    let drive = drives(core).into_iter().find(|d| d.info.root.eq_ignore_ascii_case(&root))?;
    measure_these(core, vec![drive.clone()]);
    let space = known_space().into_iter().find(|(r, _)| *r == drive.info.root).map(|(_, s)| s);
    let mut item = drive_item(&drive, space);
    if drive.slot.is_some_and(|slot| core.offline_slots().contains(&slot)) {
        item.badge = "Offline";
    }
    Some(item)
}

/// What to call the place that is searched: `Data (E:)` or the name of the folder.
pub fn title_of(core: &Core, path: &str) -> String {
    let root = path.trim_end_matches('\\');
    let drive =
        core.volumes().into_iter().find(|m| m.info.is_drive() && m.info.root.eq_ignore_ascii_case(root));
    drive.map_or_else(|| format::folder_name(path).to_string(), |d| drive_item(&d, None).name)
}

pub fn is_drive_path(path: &str) -> bool {
    matches!(path.trim_end_matches('\\').as_bytes(), [l, b':'] if l.is_ascii_alphabetic())
}

// ---- the list ---------------------------------------------------------------------------------

/// What was typed: every word has to be in the name or in the path.
struct Wanted {
    words: Vec<Term>,
    /// `d` or `d:` alone picks a drive.
    letter: Option<char>,
}

impl Wanted {
    fn new(text: &str) -> Wanted {
        let folded = fold(text.trim());
        let words = folded.split_whitespace();
        let words = words.map(|w| Term { text: w.trim_end_matches('\\').into(), kind: TermKind::Phrase });
        let letter = match folded.trim_end_matches('\\').as_bytes() {
            [l] | [l, b':'] if l.is_ascii_alphabetic() => Some(l.to_ascii_uppercase() as char),
            _ => None,
        };
        Wanted { words: words.collect(), letter }
    }

    /// 2: the name has all words, 1: some are only in the path, 0: no match.
    fn grade(&self, name: &str, path: &str) -> u8 {
        let (name, path) = (fold(name), fold(path));
        if self.words.iter().all(|w| name.contains(&w.text)) {
            return 2;
        }
        // One letter is in almost every path.
        let somewhere = |w: &Term| name.contains(&w.text) || (w.text.len() > 1 && path.contains(&w.text));
        u8::from(self.words.iter().all(somewhere))
    }

    fn fits(&self, item: &Item) -> bool {
        self.grade(&item.name, item.path().and_then(|p| p.to_str()).unwrap_or("")) > 0
    }

    fn picks(&self, drive: &Item) -> bool {
        let root = drive.path().and_then(|p| p.to_str()).and_then(|p| p.chars().next());
        self.letter.is_some() && self.letter == root.map(|c| c.to_ascii_uppercase())
    }
}

/// The three sections for a text. The order in a section stays, but names come before paths. A letter
/// alone puts its drive on top.
fn arrange(
    wanted: &Wanted,
    favorites: Vec<Item>,
    add: Option<Item>,
    drives: Vec<Item>,
    recent: Vec<Item>,
) -> Vec<Item> {
    let section = |items: Vec<Item>, title: &'static str| {
        let grade = |i: &Item| wanted.grade(&i.name, i.path().and_then(|p| p.to_str()).unwrap_or(""));
        let mut graded: Vec<(u8, Item)> =
            items.into_iter().map(|i| (grade(&i), i)).filter(|g| g.0 > 0).collect();
        graded.sort_by_key(|g| Reverse((title == DRIVES && wanted.picks(&g.1), g.0)));
        let marked = graded.into_iter().map(move |(_, item)| Item {
            hits: matcher::highlight(&item.name, &wanted.words),
            section: title,
            ..item
        });
        marked.collect::<Vec<Item>>()
    };
    let known: Vec<String> = favorites.iter().map(Item::key).collect();
    let mut out = section(favorites, FAVORITES);
    if wanted.words.is_empty() {
        out.extend(add.map(|item| Item { section: FAVORITES, ..item }));
    }
    let mut drives = section(drives, DRIVES);
    if drives.first().is_some_and(|d| wanted.picks(d)) {
        std::mem::swap(&mut out, &mut drives);
    }
    out.append(&mut drives);
    let recent = section(recent, RECENT);
    out.extend(recent.into_iter().filter(|i| !known.contains(&i.key())).take(MAX_RECENT));
    out
}

pub fn list(core: &Core, r: &Request) -> (Vec<Item>, Message) {
    let wanted = Wanted::new(&r.text);
    let offline = core.offline_slots();
    let (favorites, recent) = core.with_history(|h| {
        let folders = |list: Vec<&UsageEntry>| {
            let fits = |e: &&UsageEntry| e.is_dir && e.id.volume != APP_VOLUME;
            list.into_iter().filter(fits).cloned().collect::<Vec<_>>()
        };
        (folders(h.usage.favorites()), folders(h.usage.recent(200, format::now())))
    });
    let folder = |h: Hit| Some(Item::found(&h, &[], &offline)).filter(|i| i.is_dir() && !i.is_drive());
    // Deleted folders drop out as soon as the index knows.
    let fitting = |e: &UsageEntry| core.locate(e).and_then(folder).filter(|i| wanted.fits(i));
    let recent = recent.iter().filter(|e| !e.favorite).filter_map(fitting).take(MAX_RECENT).collect();
    let favorites = favorites.iter().filter_map(fitting).take(MAX_FAVORITES).collect();
    // The folder in the window behind, unless it is one already.
    let here = r.scope.as_deref().or(r.folder.as_deref());
    let add = here.and_then(|path| core.engine.lookup(path)).and_then(folder);
    let add = add.filter(|i| !core.is_favorite(i)).map(|i| {
        let detail = i.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        Item::new(Kind::Add(Box::new(i.clone())), format!("Add “{}” to favorites", i.name), detail)
    });
    let space = known_space();
    let drives = drives(core)
        .iter()
        .map(|d| {
            let free = space.iter().find(|(root, _)| *root == d.info.root).map(|(_, s)| *s);
            let mut item = drive_item(d, free);
            if d.slot.is_some_and(|slot| offline.contains(&slot)) {
                item.badge = "Offline";
            }
            item
        })
        .collect();
    let items = arrange(&wanted, favorites, add, drives, recent);
    let mut message = Message::default();
    if items.is_empty() {
        message.title = "No matches".into();
        message.detail = "Ctrl+B goes back to the search.".into();
    }
    (items, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(path: &str) -> Item {
        let (parent, name) = path.rsplit_once('\\').unwrap();
        Item::new(Kind::Path { path: path.into(), id: None, is_dir: true }, name, parent)
    }

    fn drive(root: &str, label: &str, space: Option<Space>) -> Item {
        let mut drive = unread(root.into());
        drive.info.label = label.into();
        drive_item(&drive, space)
    }

    fn names(text: &str) -> Vec<String> {
        let favorites = vec![folder(r"D:\Clients\Northwind"), folder(r"C:\Users\sam\Documents")];
        let add = Item::new(Kind::Add(Box::new(folder(r"D:\new"))), "Add “new” to favorites", r"D:\new");
        let drives = vec![drive("C:", "", None), drive("D:", "Data", None), drive("E:", "Media", None)];
        let recent = vec![folder(r"D:\Clients\Northwind"), folder(r"E:\Media\Northern lights")];
        let items = arrange(&Wanted::new(text), favorites, Some(add), drives, recent);
        items.into_iter().map(|i| i.name).collect()
    }

    #[test]
    fn nothing_typed_shows_everything_once_and_in_order() {
        let all = [
            "Northwind",
            "Documents",
            "Add “new” to favorites",
            "Local disk (C:)",
            "Data (D:)",
            "Media (E:)",
            "Northern lights",
        ];
        assert_eq!(names(""), all);
        assert_eq!(names("  "), all);
    }

    #[test]
    fn a_letter_picks_its_drive() {
        assert_eq!(names("d")[0], "Data (D:)");
        assert_eq!(names("C")[0], "Local disk (C:)", "also when another drive has the letter in its name");
        assert_eq!(names("e:")[0], "Media (E:)");
        assert_eq!(names(r"E:\"), ["Media (E:)", "Northern lights"], "and what is on it");
        // No such drive: an ordinary search.
        assert_eq!(names("n")[0], "Northwind");
    }

    #[test]
    fn words_are_looked_for_in_names_then_in_paths() {
        assert_eq!(names("north"), ["Northwind", "Northern lights"]);
        assert_eq!(names("clients"), ["Northwind"]);
        assert_eq!(names("sam doc"), ["Documents"]);
        assert_eq!(names(r"clients\north"), ["Northwind"]);
        assert_eq!(names("media"), ["Media (E:)", "Northern lights"]);
        assert!(names("free").is_empty());
        assert!(names("zzz").is_empty());
        let wanted = Wanted::new("rep");
        let favorites = vec![folder(r"D:\Reports\2026"), folder(r"D:\Reports")];
        let items = arrange(&wanted, favorites, None, Vec::new(), Vec::new());
        assert_eq!(items[0].name, "Reports");
        assert_eq!(items[0].hits, [(0, 3)]);
        assert!(items[1].hits.is_empty());
    }

    #[test]
    fn drives_say_what_is_free() {
        const GB: u64 = 1 << 30;
        let d = drive("D:", "Data", Some((412 * GB, 931 * GB)));
        assert_eq!((d.name.as_str(), d.detail.as_str()), ("Data (D:)", "412 GB free of 931 GB"));
        assert!(d.is_drive() && d.is_dir());
        let long = drive("D:", "Archive 2019 to 2026, do not disconnect", None);
        assert_eq!(long.name, "Archive 2019 to 2026, do… (D:)", "the letter stays in sight");
        assert_eq!(d.path().and_then(|p| p.to_str()), Some(r"D:\"));
        assert!(!folder(r"D:\x").is_drive());
        assert!(is_there(0b1000, "D:") && is_there(0b1000, "d:") && !is_there(0b1000, "C:"));
        assert!(!is_there(u32::MAX, r"\\nas\x"));
    }

    #[test]
    fn letters_without_a_volume_are_noticed() {
        let known = [unread("C:".into()), unread("e:".into()), unread(r"\\nas\x".into())];
        assert_eq!(unknown(0b11100, &known), ["D:"]);
        assert!(unknown(0b10100, &known).is_empty());
        assert_eq!(drive_item(&unread("X:".into()), None).name, "Local disk (X:)");
    }
}
