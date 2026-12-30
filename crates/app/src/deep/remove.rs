//! Deletes the selected rows, to the Recycle Bin or for good, and shows in the footer how far that is and
//! what came of it.
use search_core::StableId;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_platform::shell::remove::{remove, How, Why};

use super::actions::Ask;
use super::{tidy, Deep};
use crate::app::on_ui;
use crate::item::Item;
use crate::{format, Prompt};

/// All that a list of empty files and folders can have.
const MAX: usize = 2 * tidy::MAX_ROWS;
/// The footer is written this often at most.
const STEP: Duration = Duration::from_millis(100);
/// A result without problems leaves by itself.
const SHOWN: Duration = Duration::from_secs(10);
const FOREVER: &str = "Delete permanently";

/// What the footer says about work that runs or has ended.
pub(super) struct Said {
    text: String,
    problem: bool,
}

impl Deep {
    /// `forever`: not to the Recycle Bin.
    pub(super) fn start_delete(&self, row: usize, forever: bool) {
        if self.state.borrow().removing.is_some() {
            return;
        }
        let Some(items) = self.gather(row, MAX) else { return };
        let found = self.state.borrow().listed.clone();
        // Nothing is lost with what has nothing in it, and the red button said what it does.
        if forever && found.as_ref().is_some_and(|f| f.is_empties()) {
            return self.delete(items, found, true);
        }
        let what = crate::transfer::title(&items);
        let mut detail = match items.as_slice() {
            [item] => item.detail.clone(),
            _ => {
                let mut names: Vec<&str> = items.iter().take(3).map(|i| i.name.as_str()).collect();
                let rest = format!("and {} more", format::count(items.len().saturating_sub(3)));
                if items.len() > 3 {
                    names.push(&rest);
                }
                names.join(", ")
            }
        };
        if forever {
            detail += "\nThis does not use the Recycle Bin. You can not get them back.";
        }
        let title = match forever {
            true => format!("Delete {what} permanently?"),
            false => format!("Move {what} to the Recycle Bin?"),
        };
        let confirm = if forever { FOREVER } else { "Move to Recycle Bin" };
        let prompt = Prompt {
            title: title.into(),
            detail: detail.into(),
            confirm: confirm.into(),
            danger: true,
            input: false,
        };
        self.ask(prompt, "", 0, Ask::Delete(items, found, forever));
        self.window.set_prompt_final(forever);
        if !forever {
            self.window.set_prompt_shift(FOREVER.into());
        }
    }

    /// `found`: what the list was made of. Of files with the same content one always stays.
    pub(super) fn delete(&self, items: Vec<Item>, found: Option<Arc<tidy::Found>>, forever: bool) {
        let stop = Arc::new(AtomicBool::new(false));
        self.state.borrow_mut().removing = Some(stop.clone());
        let all = items.len();
        self.show_progress(0, all, forever);
        let owner = self.hwnd();
        let core = self.core.clone();
        self.core.run_user_job("delete", move || {
            let how = match (&found, forever) {
                (_, false) => How::RecycleBin,
                (Some(f), true) if f.is_empties() => How::ForeverIfEmpty,
                (_, true) => How::Forever,
            };
            let items = match &found {
                // Those are looked at one by one, right before each goes.
                Some(found) if how != How::ForeverIfEmpty => tidy::may_go(found, items).0,
                _ => items,
            };
            let (ids, targets): (Vec<_>, Vec<_>) =
                items.iter().filter_map(|i| Some((i.id(), i.target()?))).unzip();
            let kept = all - targets.len();
            let mut told = Instant::now();
            let results = remove(&targets, how, owner, |done| {
                if told.elapsed() >= STEP {
                    told = Instant::now();
                    let stop = stop.clone();
                    on_ui(move |app| {
                        if let Some(d) = app.deep_ui().filter(|d| d.is_removing(&stop)) {
                            d.show_progress(done, all, forever);
                        }
                    });
                }
                !stop.load(Relaxed)
            });
            let said = outcome(&results, targets.len(), kept, forever);
            let gone =
                ids.iter().zip(&results).filter(|(_, r)| r.is_ok()).filter_map(|(id, _)| *id).collect();
            on_ui(move |app| match app.deep_ui() {
                Some(d) if d.is_removing(&stop) => d.removed(said, &gone),
                // That window is closed.
                other => {
                    if said.problem {
                        core.tell("Not everything was deleted", &said.text);
                    }
                    if let Some(d) = other {
                        d.index_changed();
                    }
                }
            });
        });
    }

    fn is_removing(&self, stop: &Arc<AtomicBool>) -> bool {
        self.state.borrow().removing.as_ref().is_some_and(|s| Arc::ptr_eq(s, stop))
    }

    pub(super) fn stop_removing(&self) {
        if let Some(stop) = &self.state.borrow().removing {
            stop.store(true, Relaxed);
        }
    }

    fn removed(&self, said: Said, gone: &HashSet<StableId>) {
        let text = {
            let mut s = self.state.borrow_mut();
            s.removing = None;
            s.tidy.as_mut().and_then(|t| {
                let left = t.found.as_ref()?.without(gone);
                let text = super::tidy_text(t.job, &left);
                t.found = Some(Arc::new(left));
                Some(text)
            })
        };
        self.say(said);
        match text {
            // This list does not wait for the index.
            Some(text) => {
                self.show_tidy(&text);
                self.submit(true);
            }
            None => self.index_changed(),
        }
    }

    fn show_progress(&self, done: usize, all: usize, forever: bool) {
        self.said.stop();
        let verb = if forever { "Deleting" } else { "Moving to the Recycle Bin" };
        let text = match all {
            1 => format!("{verb}…"),
            _ => format!("{verb}: {} of {}", format::count(done), format::count(all)),
        };
        self.window.set_work(text.into());
        self.window.set_work_progress(done as f32 / all.max(1) as f32);
        self.window.set_work_problem(false);
    }

    /// In the footer until the user goes on. Not while something runs, which is shown there.
    pub(super) fn say(&self, said: Said) {
        if self.state.borrow().removing.is_some() {
            return;
        }
        self.window.set_work(said.text.into());
        self.window.set_work_progress(-1.0);
        self.window.set_work_problem(said.problem);
        self.said.stop();
        if !said.problem {
            self.said.start(slint::TimerMode::SingleShot, SHOWN, || {
                on_ui(|app| {
                    if let Some(d) = app.deep_ui() {
                        d.say_nothing();
                    }
                })
            });
        }
    }

    pub(super) fn say_problem(&self, title: &str, detail: &str) {
        self.say(Said { text: format!("{title}. {detail}"), problem: true });
    }

    pub(super) fn say_nothing(&self) {
        if self.state.borrow().removing.is_none() {
            self.said.stop();
            self.window.set_work(Default::default());
        }
    }
}

/// `tried`: how many were to be removed. `kept`: left out before, because they changed or are the last copy.
fn outcome(results: &[Result<(), Why>], tried: usize, kept: usize, forever: bool) -> Said {
    let gone = results.iter().filter(|r| r.is_ok()).count();
    let did = if forever { "deleted permanently" } else { "moved to the Recycle Bin" };
    let all = tried + kept;
    if gone == all {
        return Said { text: format!("{} {did}", format::plural(gone, "item", "items")), problem: false };
    }
    if results.len() < tried {
        let text = format!("Stopped. {} of {} items {did}", format::count(gone), format::count(all));
        return Said { text, problem: true };
    }
    let mut reasons: HashMap<&str, usize> = HashMap::new();
    for why in results.iter().filter_map(|r| r.err()) {
        *reasons.entry(because(why)).or_default() += 1;
    }
    if kept > 0 {
        reasons.insert("changed since the search, or the last file with this content", kept);
    }
    let others = if reasons.len() > 1 { ", and other reasons" } else { "" };
    let most = reasons.into_iter().max_by_key(|&(why, n)| (n, why)).map_or("", |(why, _)| why);
    let first = match gone {
        0 => "Nothing deleted".to_string(),
        n => format!("{} {did}", format::plural(n, "item", "items")),
    };
    Said { text: format!("{first}. {} stayed: {most}{others}", format::count(all - gone)), problem: true }
}

fn because(why: Why) -> &'static str {
    match why {
        Why::NoBin => "the Recycle Bin can not take it. Hold Shift to delete permanently",
        Why::InUse => "in use by another program",
        Why::NotAllowed => "Windows does not allow it",
        Why::NotEmpty => "not empty any more",
        Why::Changed => "changed since the search",
        Why::Other => "Windows could not delete it",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_became_of_them() {
        let say = |results: &[Result<(), Why>], tried, kept, forever| {
            let said = outcome(results, tried, kept, forever);
            assert_eq!(said.problem, results != vec![Ok(()); tried + kept]);
            said.text
        };
        assert_eq!(say(&[Ok(())], 1, 0, false), "1 item moved to the Recycle Bin");
        assert_eq!(say(&vec![Ok(()); 4000], 4000, 0, true), "4,000 items deleted permanently");
        let mixed = [Ok(()), Err(Why::InUse), Ok(()), Err(Why::InUse), Err(Why::NotAllowed)];
        assert_eq!(
            say(&mixed, 5, 0, true),
            "2 items deleted permanently. 3 stayed: in use by another program, and other reasons"
        );
        assert_eq!(say(&mixed[..2], 5, 0, false), "Stopped. 1 of 5 items moved to the Recycle Bin");
        let bin = say(&[Err(Why::NoBin)], 1, 0, false);
        assert!(bin.starts_with("Nothing deleted. 1 stayed: the Recycle Bin"), "{bin}");
        assert!(say(&[], 0, 2, false).starts_with("Nothing deleted. 2 stayed: changed since"));
    }
}
