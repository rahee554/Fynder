//! What deep search and the small windows do alike with several items: copying and moving to a folder,
//! tags, and dragging into another program.
use search_core::text;
use search_core::usage::tag_name;
use slint::{Timer, TimerMode};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use windows_platform::events::RawHwnd;
use windows_platform::shell::actions::{execute, Action, Target};
use windows_platform::shell::drag;

use crate::app::{on_ui, App};
use crate::core::Core;
use crate::format;
use crate::item::Item;

pub const CHOOSE: &str = "Choose a folder…";
/// Dragged at once at most: every one is looked up first, while the user holds the button.
pub const DRAG_MAX: usize = 2_000;

pub fn targets(items: &[Item]) -> Vec<Target> {
    items.iter().filter_map(Item::target).collect()
}

/// `“report.pdf”` or `3 items`.
pub fn title(items: &[Item]) -> String {
    match items {
        [item] => format!("“{}”", item.name),
        _ => format!("{} items", format::count(items.len())),
    }
}

/// What is really to be copied or moved: an item inside a selected folder goes with that folder, and what
/// is already in `dir` does not move.
fn to_transfer(items: Vec<Item>, moving: bool, dir: &Path) -> Vec<Item> {
    let folded = |p: &Path| text::fold(&p.to_string_lossy()).trim_end_matches('\\').to_string();
    let folders: HashSet<String> =
        items.iter().filter(|i| i.is_dir()).filter_map(|i| i.path()).map(|p| folded(p)).collect();
    let dir = folded(dir);
    let goes = |item: &Item| {
        let Some(path) = item.path() else { return false };
        let path = folded(path);
        let mut above = path.as_str();
        let mut first = true;
        while let Some((parent, _)) = above.rsplit_once('\\') {
            if folders.contains(parent) || (first && moving && parent == dir) {
                return false;
            }
            (above, first) = (parent, false);
        }
        true
    };
    items.into_iter().filter(goes).collect()
}

/// Copies or moves to `dir`. Windows shows the progress and asks about files that are already there.
/// False: there is nothing to do.
pub fn start(core: &Arc<Core>, items: Vec<Item>, moving: bool, dir: PathBuf) -> bool {
    let items = to_transfer(items, moving, &dir);
    if items.is_empty() {
        return false;
    }
    let job = core.clone();
    core.run_user_job("transfer", move || {
        let core = job;
        let action =
            if moving { Action::MoveTo { dir: dir.clone() } } else { Action::CopyTo { dir: dir.clone() } };
        match execute(&action, &targets(&items), 0) {
            Ok(_) => core.record_destination(&dir.to_string_lossy()),
            Err(e) if moving => core.tell("Moving did not work", &e.to_string()),
            Err(e) => core.tell("Copying did not work", &e.to_string()),
        }
        on_ui(files_changed);
        if moving {
            // Only what is gone from its place and there in the new one has moved.
            let moved: Vec<_> = items
                .iter()
                .filter_map(|i| Some((i.id()?, i.path()?, dir.join(i.path()?.file_name()?))))
                .filter(|(_, old, new)| !old.exists() && new.exists())
                .map(|(id, _, new)| (id, new))
                .collect();
            let follow = core.clone();
            core.run("follow moved", move || follow.follow_moved(&moved));
        }
    });
    true
}

fn files_changed(app: &std::rc::Rc<App>) {
    if let Some(d) = app.deep_ui() {
        d.index_changed();
    }
}

/// `work, client a` as tags, each once.
pub fn typed_tags(entry: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in entry.split([',', ';']).filter_map(tag_name) {
        if !out.iter().any(|t| text::fold(t) == text::fold(&tag)) {
            out.push(tag);
        }
    }
    out
}

/// The tags that all of the items have.
pub fn common_tags(core: &Core, items: &[Item]) -> Vec<String> {
    core.know_again(items.iter().filter_map(|i| Some((i.id()?, i.path()?.to_string_lossy().into_owned()))));
    core.with_history(|h| {
        let mut common: Option<Vec<String>> = None;
        for item in items {
            let has = item.id().map(|id| h.usage.tags_of(id)).unwrap_or_default();
            match &mut common {
                None => common = Some(has.to_vec()),
                Some(c) => c.retain(|t| has.iter().any(|h| text::fold(h) == text::fold(t))),
            }
        }
        common.unwrap_or_default()
    })
}

/// Common tags as text to edit, ready for one more.
pub fn tags_entry(common: &[String]) -> String {
    let entry = common.join(", ");
    if entry.is_empty() {
        entry
    } else {
        format!("{entry}, ")
    }
}

/// `entry` replaces the tags `before`, which all items had. False: not saved, and the user was told.
pub fn save_tags(core: &Core, items: &[Item], before: &[String], entry: &str) -> bool {
    let now = typed_tags(entry);
    let gone = |t: &&String| !now.iter().any(|n| text::fold(n) == text::fold(t));
    let removed: Vec<String> = before.iter().filter(gone).cloned().collect();
    core.change_tags(items, &now, &removed)
}

thread_local! {
    /// Sees that the button was let go while the items of a drag are still looked up.
    static HELD: Timer = Timer::default();
}
/// Number of the drag that may still begin.
static DRAG: AtomicU64 = AtomicU64::new(0);

/// A new drag. Its number is out of date once the button is let go: a later press is another one.
fn watch_button() -> u64 {
    let drag = DRAG.fetch_add(1, Relaxed) + 1;
    HELD.with(|held| {
        held.start(TimerMode::Repeated, Duration::from_millis(15), || {
            if !drag::button_down() {
                DRAG.fetch_add(1, Relaxed);
                HELD.with(Timer::stop);
            }
        });
    });
    drag
}

/// Dragged from the window `owner`. The items are looked up in the background, because a drive can be
/// slow; then the drag begins if the button is still down. `before` runs on the thread of the windows
/// right before it, `after` with whether the items were dropped somewhere else.
pub fn drag_out(
    core: &Arc<Core>,
    items: Vec<Item>,
    owner: RawHwnd,
    hide: bool,
    before: impl Fn(&App) + Send + 'static,
    after: impl Fn(&App, bool) + Send + 'static,
) {
    let paths: Vec<PathBuf> = items.iter().filter_map(|i| i.path().cloned()).take(DRAG_MAX).collect();
    let job = core.clone();
    let number = watch_button();
    core.run("drag", move || {
        let Some(files) = drag::prepare(&paths) else { return };
        on_ui(move |app| {
            if DRAG.load(Relaxed) != number || !drag::button_down() {
                return;
            }
            HELD.with(Timer::stop);
            before(app);
            let dropped = drag::run(&files, owner, hide).unwrap_or_else(|e| {
                job.tell("Dragging did not work", &e.message());
                false
            });
            after(app, dropped);
            files_changed(app);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::Kind;

    fn item(path: &str, is_dir: bool) -> Item {
        let name = path.rsplit('\\').next().unwrap_or_default();
        Item::new(Kind::Path { path: path.into(), is_dir, id: None }, name, "")
    }

    #[test]
    fn a_folder_takes_its_contents_along() {
        let items = || {
            vec![
                item(r"D:\Work", true),
                item(r"D:\Work\a.txt", false),
                item(r"D:\work\deep\b.txt", false),
                item(r"D:\Workshop\c.txt", false),
                item(r"E:\Target\d.txt", false),
            ]
        };
        let names = |moving| -> Vec<String> {
            to_transfer(items(), moving, Path::new(r"e:\target\")).into_iter().map(|i| i.name).collect()
        };
        assert_eq!(names(true), ["Work", "c.txt"], "d.txt is there already");
        assert_eq!(names(false), ["Work", "c.txt", "d.txt"]);
    }

    #[test]
    fn tags_are_typed_with_commas() {
        assert_eq!(typed_tags(" Work, client a;work,, \"x\" "), ["Work", "client a", "x"]);
        assert!(typed_tags(" , ").is_empty());
        assert_eq!((tags_entry(&[]), tags_entry(&["a".into(), "b".into()])), ("".into(), "a, b, ".into()));
    }
}
