//! What deep search and the small windows do alike with several items: copying and moving to a folder,
//! tags, and dragging into another program.
use launcher_core::settings::Dragging;
use search_core::text;
use search_core::usage::tag_name;
use slint::{Timer, TimerMode};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use windows_platform::events::RawHwnd;
use windows_platform::shell::actions::{execute, Action, ActionError, Outcome, Target};
use windows_platform::shell::batch::{self, Change};
use windows_platform::shell::drag::{self, Button, Drop};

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
        let (result, changes) = batch::transfer_to(&targets(&items), &dir, moving, 0);
        remember(&core, if moving { What::Move } else { What::Copy }, changes);
        match result {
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

/// Something that can be taken back.
pub struct Done {
    number: u64,
    what: What,
    changes: Vec<Change>,
    /// Taking it back failed before. It is offered once more, and then no longer in the way of the others.
    failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Copy,
    Move,
    Rename,
}

const DONE_MAX: usize = 10;

pub fn remember(core: &Core, what: What, changes: Vec<Change>) {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    if changes.is_empty() {
        return;
    }
    if what != What::Copy {
        core.basket_moved(&changes);
    }
    let mut done = core.done.lock();
    if done.len() >= DONE_MAX {
        done.remove(0);
    }
    done.push(Done { number: NUMBER.fetch_add(1, Relaxed), what, changes, failed: false });
}

/// The last thing that was done: its number, and the question before it is taken back.
pub fn last_done(core: &Core) -> Option<(u64, String, String)> {
    let done = core.done.lock();
    let Done { number, what, changes, .. } = done.last()?;
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let folder = |p: &Path| p.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let items = match changes.as_slice() {
        [c] => format!("“{}”", name(&c.to)),
        _ => format::plural(changes.len(), "item", "items"),
    };
    let first = changes.first()?;
    let (title, detail) = match what {
        What::Copy => (
            format!("Undo copying {items}?"),
            format!(
                "What was copied to {} goes to the Recycle Bin, a folder with everything that is in it now. The originals stay.",
                folder(&first.to)
            ),
        ),
        What::Move => (format!("Undo moving {items}?"), {
            let same = changes.iter().all(|c| c.from.parent() == first.from.parent());
            let place = if same { folder(&first.from) } else { "the folders they came from".into() };
            format!("Back from {} to {place}.", folder(&first.to))
        }),
        What::Rename => (
            format!("Undo renaming {items}?"),
            match changes.as_slice() {
                [c] => format!("It is called “{}” again.", name(&c.from)),
                _ => "They get their old names back.".into(),
            },
        ),
    };
    Some((*number, title, detail))
}

/// Takes back what `last_done` described, unless something else was done since.
pub fn undo(core: &Arc<Core>, number: u64) {
    let Some(done) = ({
        let mut all = core.done.lock();
        if all.last().is_some_and(|d| d.number == number) {
            all.pop()
        } else {
            None
        }
    }) else {
        return;
    };
    let job = core.clone();
    core.run_user_job("undo", move || {
        let core = job;
        let Done { what, mut changes, failed, .. } = done;
        let backwards = |c: &Change| Change::new(c.to.clone(), c.from.clone());
        let (result, left) = match what {
            What::Copy => batch::recycle_copies(&changes, 0),
            What::Move => {
                let ids: Vec<_> = changes
                    .iter()
                    .filter_map(|c| Some((core.engine.lookup(&c.to.to_string_lossy())?.id, c.from.clone())))
                    .collect();
                let (result, left) = batch::move_back(&changes, 0);
                let back: Vec<Change> =
                    changes.iter().filter(|c| c.from.exists() && !c.to.exists()).map(backwards).collect();
                core.basket_moved(&back);
                let follow = core.clone();
                core.run("follow moved", move || {
                    follow.follow_moved(&ids.into_iter().filter(|(_, p)| p.exists()).collect::<Vec<_>>())
                });
                (result, left)
            }
            What::Rename => {
                let (result, back, left) = batch::rename_back(&changes);
                core.basket_moved(&back);
                changes.retain(|c| !back.iter().any(|b| b.from == c.to));
                (result.map(|()| Outcome::Done), left)
            }
        };
        match &result {
            Ok(Outcome::Cancelled) => {}
            Ok(_) if left > 0 => core.tell(
                "Not everything was taken back",
                &format!(
                    "{} or the place is taken.",
                    format::plural(left, "item was changed", "items were changed")
                ),
            ),
            Ok(_) => {}
            Err(e) => core.tell("That could not be taken back", &e.to_string()),
        }
        // The rest can be tried again. Without a Recycle Bin that would never work.
        let (again, failed) = match result {
            Ok(outcome) => (outcome == Outcome::Cancelled, failed),
            Err(e) => (!failed && !matches!(e, ActionError::NoRecycleBin(_)), true),
        };
        match what {
            What::Copy => changes.retain(Change::is_untouched_copy),
            What::Move => changes.retain(Change::can_go_back),
            What::Rename => changes = batch::names_to_go_back(&changes).into_iter().cloned().collect(),
        }
        if again && !changes.is_empty() {
            core.done.lock().push(Done { number, what, changes, failed });
        }
        on_ui(files_changed);
    });
}

/// Gives one item another name.
pub fn rename(core: &Core, target: Target, new_name: String) -> Result<(), ActionError> {
    let from = target.path.clone();
    if let Outcome::Created(new) = execute(&Action::Rename { new_name }, &[target], 0)? {
        let changes = new.into_iter().take(1).map(|to| Change::new(from.clone(), to)).collect();
        remember(core, What::Rename, changes);
    }
    Ok(())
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
fn watch_button(button: Button) -> u64 {
    let drag = DRAG.fetch_add(1, Relaxed) + 1;
    HELD.with(|held| {
        held.start(TimerMode::Repeated, Duration::from_millis(15), move || {
            if !drag::button_down(button) {
                DRAG.fetch_add(1, Relaxed);
                HELD.with(Timer::stop);
            }
        });
    });
    drag
}

/// Dragged from the window `owner`. The items are looked up in the background, because a drive can be
/// slow; then the drag begins if the button is still down. `before` runs on the thread of the windows
/// right before it, `after` with whether the items were dropped somewhere else. With the right button
/// Windows asks what to do where they are dropped.
pub fn drag_out(
    core: &Arc<Core>,
    items: Vec<Item>,
    owner: RawHwnd,
    hide: bool,
    button: Button,
    before: impl Fn(&App) + Send + 'static,
    after: impl Fn(&App, bool) + Send + 'static,
) {
    let paths: Vec<PathBuf> = items.iter().filter_map(|i| i.path().cloned()).take(DRAG_MAX).collect();
    let job = core.clone();
    let number = watch_button(button);
    let drop = match core.settings().general.dragging {
        Dragging::Windows => Drop::Windows,
        Dragging::Copy => Drop::Copy,
        Dragging::Move => Drop::Move,
    };
    core.run("drag", move || {
        let Some(files) = drag::prepare(&paths) else { return };
        on_ui(move |app| {
            if DRAG.load(Relaxed) != number || !drag::button_down(button) {
                return;
            }
            HELD.with(Timer::stop);
            before(app);
            let dropped = drag::run(&files, owner, hide, button, drop).unwrap_or_else(|e| {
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
