//! What can be done with the selected rows: open, reveal, the Windows menu, clipboard, Recycle Bin,
//! rename and saving the search.
use index_engine::SortKey;
use search_core::text;
use slint::winit_030::WinitWindowAccessor;
use slint::ComponentHandle;
use slint::{ModelRc, VecModel};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows_platform::input::window;
use windows_platform::shell::actions::{copy_text, execute, Action};
use windows_platform::shell::batch;
use windows_platform::shell::context_menu::{self, MenuOutcome};
use windows_platform::shell::drag::Button;
use windows_platform::shell::pick;

use super::export::{self, Format};
use super::names::{self, stem_end, How};
use super::{query, tidy, Deep};
use crate::app::{on_ui, App};
use crate::exec::{self, Context, Open};
use crate::item::Item;
use crate::ticks::let_go;
use crate::transfer::{self, targets, What, CHOOSE};
use crate::{format, Modifiers, NameRow, Prompt};

/// Opening more than this asks first.
const ASK_ABOVE: usize = 10;
/// Tags are looked at one item after the other.
const TAG_MAX: usize = 1_000;
/// Tags in the list to choose from; the others are typed, `tag:name`.
const TAG_ROWS: usize = 14;
const ANY_TAG: &str = "Any tag";
const EXPORTS: [&str; 3] = ["Save as a CSV file…", "Save the paths as text…", "Copy as a table"];
/// The order is that of `menu_chosen`.
const TIDY: [&str; 5] = [
    "Duplicate files",
    "Empty files, 0 bytes",
    "Empty folders",
    "Large files, over 100 MB",
    "Not changed for two years",
];
const OPEN_MAX: usize = 100;
const ACT_MAX: usize = 10_000;
/// Items the Windows menu is asked for at most.
const MENU_MAX: usize = 100;

pub enum Ask {
    Open(Vec<Item>, Open),
    /// With what the list on screen was made of, if it shows duplicates: one of each stays.
    Delete(Vec<Item>, Option<std::sync::Arc<tidy::Found>>),
    Rename(Box<Item>),
    /// Take back the last thing done, by its number.
    Undo(u64),
    /// Copy or move (true) to this folder.
    Transfer(Vec<Item>, bool, PathBuf),
    /// Give tags. The names are those that all of the items have now.
    Tag(Vec<Item>, Vec<String>),
    Save,
    /// The name of a new basket (true), or of the current one.
    Basket(bool),
    /// Empty or delete the basket of this name.
    Discard(String),
    /// Remove the saved search of this name.
    Forget(String),
}

/// What an entry of the list of baskets does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum InBaskets {
    Go(usize),
    New,
    /// Gives the current one a name, or another one.
    Name,
    /// Empties the one without a name, deletes one with a name.
    Discard,
}

/// The baskets with the number of their items, then what can be done.
fn basket_menu(all: &[(String, usize)], current: usize) -> Vec<(String, InBaskets)> {
    let title = |(i, (name, count)): (usize, &(String, usize))| {
        let name = if name.is_empty() { "Without a name" } else { name };
        (format!("{name} ({})", format::count(*count)), InBaskets::Go(i))
    };
    let mut out: Vec<_> = all.iter().enumerate().map(title).collect();
    out.push(("New basket…".into(), InBaskets::New));
    let filled = all.get(current).is_some_and(|b| b.1 > 0);
    if current > 0 {
        out.push(("Rename this basket…".into(), InBaskets::Name));
        out.push(("Delete this basket…".into(), InBaskets::Discard));
    } else if filled {
        out.push(("Name this basket…".into(), InBaskets::Name));
        out.push(("Empty this basket…".into(), InBaskets::Discard));
    }
    out
}

/// A name that fits on a button.
fn short_name(name: &str) -> String {
    match name.char_indices().nth(18) {
        Some((end, _)) => format!("{}…", name[..end].trim_end()),
        None => name.to_string(),
    }
}

/// The window that renames several items.
pub struct Names {
    items: Vec<Item>,
    /// The new names, in the order of `items`. Empty while they can not be used.
    new: Vec<String>,
    /// They are being renamed: nothing may change until that is done.
    running: bool,
    number: u64,
}

impl Deep {
    fn one(&self, row: usize) -> Option<Item> {
        self.rows.hit(row).map(|hit| Item::from_hit(&hit, &[]))
    }

    /// The selection, or the row alone when nothing is selected. `None`: nothing to act on, and the
    /// user has been told why if there is a reason.
    fn gather(&self, row: usize, max: usize) -> Option<Vec<Item>> {
        let picked: Vec<usize> = {
            let selection = self.rows.selection.borrow();
            match selection.count() {
                0 => vec![row],
                n if n > max => {
                    drop(selection);
                    let detail = format!("Select up to {}.", format::count(max));
                    self.warn("Too many items selected", &detail);
                    return None;
                }
                _ => selection.iter().collect(),
            }
        };
        let items: Vec<Item> = picked.into_iter().filter_map(|i| self.one(i)).collect();
        (!items.is_empty()).then_some(items)
    }

    pub(super) fn activate(&self, row: usize, mods: Modifiers) {
        {
            let mut s = self.state.borrow_mut();
            // The rows still belong to the text before the last key. Unless one of them was chosen on
            // purpose, the user means the first of the new ones.
            let chosen = s.selections != s.selections_asked || row as i32 != self.window.get_current();
            if s.typing && !chosen {
                s.waiting = Some(mods);
                return;
            }
        }
        let Some(items) = self.gather(row, OPEN_MAX) else { return };
        let how = match (mods.ctrl, mods.shift) {
            (true, true) => Open::Admin,
            (false, true) => Open::Reveal,
            _ => Open::Default,
        };
        let confirm = items.iter().find_map(exec::needs_confirmation);
        let many_admins = how == Open::Admin && items.len() > 1;
        if items.len() <= ASK_ABOVE && confirm.is_none() && !many_admins {
            return self.open_items(items, how);
        }
        let n = format::count(items.len());
        let (title, label) = match confirm {
            Some((title, label)) => (title.to_string(), label),
            None if how == Open::Reveal => (format!("Show {n} items in their folders?"), "Show"),
            None if how == Open::Admin => (format!("Open {n} items as administrator?"), "Open"),
            None => (format!("Open {n} items?"), "Open"),
        };
        let prompt = Prompt { title: title.into(), confirm: label.into(), ..Default::default() };
        self.ask(prompt, "", 0, Ask::Open(items, how));
    }

    fn open_items(&self, items: Vec<Item>, how: Open) {
        let context = Context {
            host: None,
            folder: self.state.borrow().scope.clone(),
            query: self.window.get_query().into(),
        };
        let core = self.core.clone();
        self.core.run("open", move || {
            for item in items {
                match exec::open(&core, &item, &context, how) {
                    Ok(()) => core.record_open(&item, &context.query),
                    Err(why) => core.tell(&format!("“{}” could not be opened", item.name), &why),
                }
            }
        });
    }

    pub(super) fn command(self: &Rc<Self>, id: &str) {
        let row = self.window.get_current().max(0) as usize;
        let action = match id {
            "copy" => Action::CopyFiles,
            "cut" => Action::CutFiles,
            "copy-path" => Action::CopyPath,
            "rename" => {
                if self.rows.selection.borrow().count() > 1 {
                    return self.start_names(row);
                }
                if let Some(item) = self.one(row) {
                    self.start_rename(item);
                }
                return;
            }
            "hidden" => {
                {
                    let mut s = self.state.borrow_mut();
                    // Hidden files are never brought to a folder.
                    if s.gather.is_some() {
                        return;
                    }
                    s.hidden = !s.hidden;
                }
                return self.submit(true);
            }
            "gather" => {
                let folder = self.state.borrow().gather.clone();
                return folder.into_iter().for_each(|dir| self.start_transfer(true, dir));
            }
            "gather-stop" => {
                self.state.borrow_mut().gather = None;
                self.show_gather();
                return self.submit(false);
            }
            "delete" => return self.start_delete(row),
            "tag" => return self.start_tags(row),
            "undo" => return self.start_undo(),
            "tidy-copies" => return self.start_tidy(tidy::Job::Duplicates),
            "tidy-files" => return self.start_tidy(tidy::Job::EmptyFiles),
            "tidy-folders" => return self.start_tidy(tidy::Job::EmptyFolders),
            "tidy-stop" => {
                self.stop_tidy();
                return self.submit(false);
            }
            "tidy-tick" => {
                self.rows.tick_copies();
                return self.select(|_| {});
            }
            "basket" => return self.change_basket(row),
            "read-again" => {
                let scope = self.state.borrow().scope.clone();
                let folder = scope.or_else(|| Some(self.rows.hit(row)?.parent().to_string()));
                return match folder {
                    Some(folder) => self.read_again(&folder),
                    None => self.warn("Which folder?", "Select a file first, or search in a folder."),
                };
            }
            "basket-show" => {
                let on = self.state.borrow().basket;
                return self.show_basket(!on);
            }
            _ => return,
        };
        let Some(items) = self.gather(row, ACT_MAX) else { return };
        let core = self.core.clone();
        self.core.run("copy", move || {
            if let Err(e) = execute(&action, &targets(&items), 0) {
                core.tell("Copying did not work", &e.to_string());
            }
        });
    }

    /// Reads a folder, or a whole drive, from the disk again. The list follows by itself.
    pub(super) fn read_again(&self, folder: &str) {
        if self.core.engine.reread(folder) {
            let name = format::folder_name(folder);
            self.window.set_summary(format!("Reading {name} again…").into());
        } else {
            self.warn("This folder is not read", "It is not indexed, or its drive is paused.");
        }
    }

    fn start_delete(&self, row: usize) {
        let Some(items) = self.gather(row, ACT_MAX) else { return };
        let (title, detail) = match items.as_slice() {
            [item] => (format!("Move “{}” to the Recycle Bin?", item.name), item.detail.clone()),
            _ => {
                let mut names: Vec<&str> = items.iter().take(3).map(|i| i.name.as_str()).collect();
                let rest = format!("and {} more", format::count(items.len().saturating_sub(3)));
                if items.len() > 3 {
                    names.push(&rest);
                }
                let title = format!("Move {} items to the Recycle Bin?", format::count(items.len()));
                (title, names.join(", "))
            }
        };
        let prompt = Prompt {
            title: title.into(),
            detail: detail.into(),
            confirm: "Move to Recycle Bin".into(),
            danger: true,
            input: false,
        };
        let found = self.state.borrow().listed.clone();
        self.ask(prompt, "", 0, Ask::Delete(items, found));
    }

    fn sort_on(&self, key: SortKey, descending: bool) {
        self.stop_tidy();
        let mut s = self.state.borrow_mut();
        (s.sort, s.descending) = (key, descending);
    }

    fn current_row(&self) -> usize {
        self.window.get_current().max(0) as usize
    }

    /// The list of tags, or of the folders that were used before.
    pub(super) fn menu_wanted(self: &Rc<Self>, id: &str) {
        let (entries, on) = if id == "tags" {
            let mut tags = self.core.with_history(|h| h.usage.tags());
            // The most used ones, then by name.
            tags.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
            tags.truncate(TAG_ROWS);
            tags.sort_by_key(|(name, _)| text::fold(name));
            let names: Vec<String> =
                std::iter::once(ANY_TAG.to_string()).chain(tags.into_iter().map(|t| t.0)).collect();
            let tag = self.state.borrow().tag.clone();
            let on = tag.map_or(Some(0), |tag| names.iter().position(|n| *n == tag));
            (names, on)
        } else if id == "export" {
            (EXPORTS.map(str::to_string).to_vec(), None)
        } else if id == "tidy" {
            (TIDY.map(str::to_string).to_vec(), None)
        } else if id == "baskets" {
            let (all, current) = self.core.baskets();
            (basket_menu(&all, current).into_iter().map(|(label, _)| label).collect(), Some(current))
        } else {
            let known = self.core.with_history(|h| h.destinations.clone());
            if known.is_empty() {
                return self.choose_folder(id);
            }
            (known.into_iter().chain([CHOOSE.to_string()]).collect(), None)
        };
        let shown: Vec<slint::SharedString> = entries.iter().map(|e| e.as_str().into()).collect();
        self.state.borrow_mut().menu = entries;
        self.window.set_menu_items(ModelRc::new(VecModel::from(shown)));
        self.window.invoke_open_menu(id.into(), on.map_or(-1, |i| i as i32));
    }

    pub(super) fn menu_chosen(self: &Rc<Self>, id: &str, index: usize) {
        let Some(entry) = self.state.borrow().menu.get(index).cloned() else { return };
        match id {
            "tags" => {
                self.state.borrow_mut().tag = (index > 0).then_some(entry);
                self.show_tags();
                self.submit(false);
            }
            "export" => self.export([Format::Csv, Format::Paths, Format::Table][index.min(2)]),
            "tidy" => match index {
                0 => self.start_tidy(tidy::Job::Duplicates),
                1 => self.start_tidy(tidy::Job::EmptyFiles),
                2 => self.start_tidy(tidy::Job::EmptyFolders),
                3 => {
                    self.sort_on(SortKey::Size, true);
                    self.add_words("size:>100mb");
                }
                _ => {
                    self.sort_on(SortKey::Size, true);
                    let years = format::day(format::now() - 2 * 365 * 86_400);
                    self.add_words(&format!("modified:<{years}"));
                }
            },
            "baskets" => {
                let (all, current) = self.core.baskets();
                let menu = basket_menu(&all, current);
                if let Some((_, what)) = menu.into_iter().nth(index).filter(|(label, _)| *label == entry) {
                    self.baskets(what);
                }
            }
            _ if entry == CHOOSE => self.choose_folder(id),
            "bring" => self.start_gather(entry.into()),
            _ => self.start_transfer(id == "move-to", entry.into()),
        }
    }

    fn choose_folder(self: &Rc<Self>, id: &str) {
        let (bring, moving) = (id == "bring", id == "move-to");
        // Taken now: the list may be made again while the dialog is open.
        let items = if bring { Some(Vec::new()) } else { self.gather(self.current_row(), ACT_MAX) };
        let Some(items) = items else { return };
        let owner = self.hwnd();
        let core = self.core.clone();
        self.core.run_user_job("choose folder", move || match pick::folder(owner) {
            Ok(Some(dir)) => on_ui(move |app| {
                if let Some(d) = app.deep_ui() {
                    window::activate(owner);
                    if bring {
                        d.core.record_destination(&dir.to_string_lossy());
                        d.start_gather(dir);
                    } else {
                        d.transfer(items, moving, dir);
                    }
                }
            }),
            Ok(None) => {}
            Err(e) => core.tell("The folder could not be chosen", &e.message()),
        });
    }

    /// To a folder of the list. One wrong key could send files there, so it asks first.
    fn start_transfer(&self, moving: bool, dir: PathBuf) {
        let Some(items) = self.gather(self.current_row(), ACT_MAX) else { return };
        let (verb, what) = (if moving { "Move" } else { "Copy" }, transfer::title(&items));
        let prompt = Prompt {
            title: format!("{verb} {what} to this folder?").into(),
            detail: dir.to_string_lossy().as_ref().into(),
            confirm: verb.into(),
            ..Default::default()
        };
        self.ask(prompt, "", 0, Ask::Transfer(items, moving, dir));
    }

    fn transfer(&self, items: Vec<Item>, moving: bool, dir: PathBuf) {
        if !transfer::start(&self.core, items, moving, dir) {
            self.warn("Nothing to move", "Everything selected is already in that folder.");
        }
    }

    /// The selection is dragged with the mouse, into any program.
    pub(super) fn drag(&self, row: usize, right: bool) {
        let Some(items) = self.gather(row, transfer::DRAG_MAX) else { return };
        let button = if right { Button::Right } else { Button::Left };
        let before = move |app: &App| {
            if let Some(d) = app.deep_ui() {
                let_go(d.window.window(), button);
            }
        };
        transfer::drag_out(&self.core, items, self.hwnd(), false, button, before, |_, _| {});
    }

    fn start_tags(&self, row: usize) {
        let Some(items) = self.gather(row, TAG_MAX) else { return };
        let common = transfer::common_tags(&self.core, &items);
        let known = self.core.with_history(|h| h.usage.tags());
        let mut detail = "Separate several with a comma. Then tag: and a name finds them again.".to_string();
        if !known.is_empty() {
            let names: Vec<&str> = known.iter().take(12).map(|(name, _)| name.as_str()).collect();
            detail = format!("Separate several with a comma. In use: {}", names.join(", "));
        }
        let prompt = Prompt {
            title: format!("Tags of {}", transfer::title(&items)).into(),
            detail: detail.into(),
            confirm: "Save".into(),
            input: true,
            danger: false,
        };
        let entry = transfer::tags_entry(&common);
        self.ask(prompt, &entry, 0, Ask::Tag(items, common));
    }

    fn start_rename(&self, item: Item) {
        let end = stem_end(&item.name, item.is_dir());
        let name = item.name.clone();
        let prompt = Prompt {
            title: "Rename".into(),
            detail: item.detail.as_str().into(),
            confirm: "Rename".into(),
            input: true,
            danger: false,
        };
        self.ask(prompt, &name, end, Ask::Rename(Box::new(item)));
    }

    // ---- renaming several ---------------------------------------------------------------------

    fn start_names(&self, row: usize) {
        let Some(items) = self.gather(row, names::MAX) else { return };
        self.window.set_names_title(format!("Rename {}", transfer::title(&items)).into());
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Relaxed);
        self.state.borrow_mut().names = Some(Names { items, new: Vec::new(), running: false, number });
        self.window.invoke_open_names();
    }

    pub(super) fn names_edited(&self, mode: i32, first: &str, second: &str, case: i32) {
        let mut s = self.state.borrow_mut();
        let Some(n) = s.names.as_mut().filter(|n| !n.running) else { return };
        let start = second.trim().parse::<usize>();
        let how = match mode {
            0 => How::Replace { find: first.into(), with: second.into() },
            1 => How::Number { name: first.into(), start: start.clone().unwrap_or(1) },
            _ => How::Case(case),
        };
        let old: Vec<names::Old> = n
            .items
            .iter()
            .map(|i| names::Old { folder: &i.detail, name: &i.name, is_dir: i.is_dir() })
            .collect();
        // Nothing typed yet: the names as they are.
        let idle = matches!(&how, How::Number { name, .. } if name.trim().is_empty());
        let how = if idle { How::Replace { find: String::new(), with: String::new() } } else { how };
        let new = names::plan(&old, &how);
        let rows: Vec<NameRow> = n
            .items
            .iter()
            .zip(&new)
            .map(|(old, new)| NameRow {
                old: old.name.as_str().into(),
                new: new.name.as_str().into(),
                different: old.name != new.name,
                problem: new.problem.unwrap_or_default().into(),
            })
            .collect();
        let different = rows.iter().filter(|r| r.different).count();
        let bad = new.iter().filter(|n| n.problem.is_some()).count();
        let no_number = mode == 1 && !idle && start.is_err();
        let summary = if no_number {
            "Type a whole number to start with".to_string()
        } else if bad > 0 {
            format!("{} can not be used", format::plural(bad, "name", "names"))
        } else if different == 0 {
            "No name changes yet. Extensions always stay.".into()
        } else {
            format!("{} of {} change", format::count(different), format::count(rows.len()))
        };
        let ready = different > 0 && bad == 0 && !no_number;
        n.new = if ready { new.into_iter().map(|n| n.name).collect() } else { Vec::new() };
        drop(s);
        self.window.set_names(ModelRc::new(VecModel::from(rows)));
        self.window.set_names_summary(summary.into());
        self.window.set_names_problem(bad > 0 || no_number);
        self.window.set_names_ready(ready);
    }

    pub(super) fn names_accepted(&self) {
        let (todo, number) = {
            let mut s = self.state.borrow_mut();
            let Some(n) = s.names.as_mut().filter(|n| !n.running && !n.new.is_empty()) else { return };
            n.running = true;
            let target = |i: &Item| i.target().unwrap_or_else(|| PathBuf::new().into());
            (n.items.iter().map(target).zip(n.new.iter().cloned()).collect::<Vec<_>>(), n.number)
        };
        self.window.set_names_ready(false);
        self.window.set_names_summary("Renaming…".into());
        let core = self.core.clone();
        self.core.run_user_job("rename many", move || {
            let (result, done) = batch::rename_many(&todo);
            let some = done.len();
            transfer::remember(&core, What::Rename, done);
            on_ui(move |app| {
                // Another window for other items may be open by now.
                let same = |d: &Rc<Deep>| d.state.borrow().names.as_ref().is_some_and(|n| n.number == number);
                let window = app.deep_ui().filter(same);
                match (result, window) {
                    (Ok(()), Some(d)) => d.close_names(),
                    (Ok(()), None) => {}
                    // Nothing changed: stay, so that it can be corrected.
                    (Err(e), Some(d)) if some == 0 => {
                        if let Some(n) = &mut d.state.borrow_mut().names {
                            n.running = false;
                        }
                        // With what was typed in the meantime.
                        d.window.invoke_renew_names();
                        d.window.set_names_summary(e.to_string().into());
                        d.window.set_names_problem(true);
                    }
                    (Err(e), window) => {
                        if let Some(d) = window {
                            d.close_names();
                        }
                        let what = match some {
                            0 => "Nothing was renamed".to_string(),
                            n => format!(
                                "{} renamed, then it stopped",
                                format::plural(n, "item was", "items were")
                            ),
                        };
                        app.core.tell(&what, &e.to_string());
                    }
                }
                if let Some(d) = app.deep_ui() {
                    d.index_changed();
                }
            });
        });
    }

    pub(super) fn close_names(&self) {
        self.window.invoke_close_names();
        self.names_cancelled();
    }

    pub(super) fn names_cancelled(&self) {
        self.state.borrow_mut().names = None;
        self.window.set_names(Default::default());
    }

    // ---- taking back, the basket, the list as a file --------------------------------------------

    fn start_undo(&self) {
        let Some((number, title, detail)) = transfer::last_done(&self.core) else {
            return self.warn("Nothing to take back", "Copies, moves and new names can be taken back.");
        };
        let prompt = Prompt {
            title: title.into(),
            detail: detail.into(),
            confirm: "Undo".into(),
            ..Default::default()
        };
        self.ask(prompt, "", 0, Ask::Undo(number));
    }

    /// Puts the selection in the basket, or takes it out if all of it is in there.
    fn change_basket(&self, row: usize) {
        let Some(items) = self.gather(row, ACT_MAX) else { return };
        let items: Vec<_> = items.iter().filter_map(|i| Some((i.id()?, i.path()?.clone()))).collect();
        if !self.core.change_basket(&items) {
            return self.warn("The basket is full", "Copy, move or take out something first.");
        }
        let on = self.state.borrow().basket;
        self.show_basket(on);
    }

    /// `on`: only what is in the basket.
    pub(super) fn show_basket(&self, on: bool) {
        let count = self.core.basket_len();
        let changed = {
            let mut s = self.state.borrow_mut();
            let on = on && count > 0;
            // What is taken out disappears from the list.
            let changed = s.basket != on || on;
            s.basket = on;
            changed
        };
        let (all, current) = self.core.baskets();
        self.window.set_basket_count(i32::try_from(count).unwrap_or(i32::MAX));
        self.window.set_basket_on(on && count > 0);
        self.window.set_basket_name(short_name(&all[current].0).into());
        self.window.set_has_baskets(all.len() > 1);
        if changed {
            self.submit(false);
        }
    }

    /// An entry of the list of baskets.
    fn baskets(&self, what: InBaskets) {
        let ask = |title: &str, detail: &str, label: &str, text: &str, new| {
            let prompt = Prompt {
                title: title.into(),
                detail: detail.into(),
                confirm: label.into(),
                input: true,
                danger: false,
            };
            self.ask(prompt, text, text.len(), Ask::Basket(new));
        };
        let (all, current) = self.core.baskets();
        let name = all[current].0.as_str();
        match what {
            InBaskets::Go(index) => {
                self.core.with_baskets(|b| b.choose(index));
                self.show_basket(true);
            }
            InBaskets::New => {
                let count = self.rows.selection.borrow().count();
                let detail = match count {
                    0 => "It is empty at first. Alt+B puts files into it.".to_string(),
                    n => format!("{} selected now go into it.", format::plural(n, "item", "items")),
                };
                ask("New basket", &detail, "Create", "", true);
            }
            InBaskets::Name if current == 0 => {
                ask("Name this basket", "Then it is still there after Fynder was closed.", "Save", "", false)
            }
            InBaskets::Name => ask("Rename this basket", "", "Rename", name, false),
            InBaskets::Discard => {
                let title = match current {
                    0 => "Empty the basket?".to_string(),
                    _ => format!("Delete the basket “{name}”?"),
                };
                let prompt = Prompt {
                    title: title.into(),
                    detail: "The files themselves stay where they are.".into(),
                    confirm: if current == 0 { "Empty" } else { "Delete" }.into(),
                    ..Default::default()
                };
                self.ask(prompt, "", 0, Ask::Discard(all[current].0.clone()));
            }
        }
    }

    pub(super) fn empty_basket(&self) {
        self.baskets(InBaskets::Discard);
    }

    /// The name for a new basket, or another one for the current one.
    fn name_basket(&self, new: bool, name: &str) {
        let selected = new && self.rows.selection.borrow().count() > 0;
        let done = self.core.with_baskets(|b| if new { b.create(name) } else { b.name(name) });
        if let Err(why) = done {
            self.window.set_prompt_error(why.into());
            self.state.borrow_mut().ask = Some(Ask::Basket(new));
            return;
        }
        self.window.invoke_close_prompt();
        if selected {
            return self.change_basket(self.current_row());
        }
        let on = self.state.borrow().basket;
        self.show_basket(on);
    }

    /// The selected rows, or all of them if nothing is selected.
    fn export(self: &Rc<Self>, how: Format) {
        let hits = self.rows.hits();
        let rows: Vec<_> = {
            let selection = self.rows.selection.borrow();
            match selection.count() {
                0 => hits.to_vec(),
                _ => selection.iter().filter_map(|i| hits.get(i).copied()).collect(),
            }
        };
        if how == Format::Table && rows.len() > export::TABLE_MAX {
            let detail = format!(
                "Up to {} rows can be copied. Save them as a file.",
                format::count(export::TABLE_MAX)
            );
            return self.warn("Too many rows to copy", &detail);
        }
        let owner = self.hwnd();
        let core = self.core.clone();
        self.core.run_user_job("export", move || {
            if how == Format::Table {
                let (text, count) = export::text(&core, &rows, how);
                return match copy_text(&text, 0) {
                    Ok(()) => said(format!("{} copied", format::plural(count, "row", "rows"))),
                    Err(e) => core.tell("Copying did not work", &e.to_string()),
                };
            }
            let kind = if how == Format::Csv { ("CSV table", "csv") } else { ("Text", "txt") };
            let path = match pick::save_file(owner, "Fynder results", kind) {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(e) => return core.tell("The file could not be chosen", &e.message()),
            };
            match export::write(&core, &rows, how, &path) {
                Ok(count) => said(format!("{} saved", format::plural(count, "row", "rows"))),
                Err(e) => core.tell("The list could not be saved", &e.to_string()),
            }
            on_ui(move |app| {
                if app.deep_ui().is_some_and(|d| d.is_open()) {
                    window::activate(owner);
                }
            });
        });
    }

    pub(super) fn start_save(&self) {
        let text = self.window.get_query();
        if text.trim().is_empty() {
            return self.warn("Nothing to save", "Type a search first.");
        }
        let known = {
            let s = self.state.borrow();
            query::find(&s.saved, s.scope.as_deref().unwrap_or_default(), &text).map(|f| f.name.clone())
        };
        if let Some(name) = known {
            let prompt = Prompt {
                title: format!("Remove the saved search “{name}”?").into(),
                confirm: "Remove".into(),
                ..Default::default()
            };
            return self.ask(prompt, "", 0, Ask::Forget(name));
        }
        let prompt = Prompt {
            title: "Save this search".into(),
            detail: "It appears as a filter next to the others.".into(),
            confirm: "Save".into(),
            input: true,
            danger: false,
        };
        self.ask(prompt, text.trim(), text.trim().len(), Ask::Save);
    }

    fn ask(&self, prompt: Prompt, text: &str, select_end: usize, ask: Ask) {
        {
            let mut s = self.state.borrow_mut();
            s.ask = Some(ask);
            s.ask_number += 1;
        }
        self.window.set_prompt(prompt);
        self.window.set_prompt_error(Default::default());
        self.window.invoke_open_prompt(text.into(), i32::try_from(select_end).unwrap_or(i32::MAX));
    }

    pub(super) fn prompt_cancelled(&self) {
        let mut s = self.state.borrow_mut();
        s.ask = None;
        s.ask_number += 1;
    }

    pub(super) fn prompt_accepted(self: &Rc<Self>, text: &str) {
        // Empty while a rename is under way, so a second Enter does nothing.
        let Some(ask) = self.state.borrow_mut().ask.take() else { return };
        match ask {
            Ask::Open(items, how) => {
                self.window.invoke_close_prompt();
                self.open_items(items, how);
            }
            Ask::Delete(items, found) => {
                self.window.invoke_close_prompt();
                let core = self.core.clone();
                self.core.run_user_job("delete", move || {
                    let items = match found {
                        Some(found) => {
                            let (items, left) = tidy::may_go(&found, items);
                            if left > 0 {
                                core.tell(
                                    &format!("{} stayed", format::plural(left, "item", "items")),
                                    "One file with each content always stays, and so does what has changed.",
                                );
                            }
                            items
                        }
                        None => items,
                    };
                    if items.is_empty() {
                        return;
                    }
                    if let Err(e) = execute(&Action::Recycle, &targets(&items), 0) {
                        core.tell("That could not be moved to the Recycle Bin", &e.to_string());
                    }
                    on_ui(|app| {
                        if let Some(d) = app.deep_ui() {
                            d.index_changed();
                        }
                    });
                });
            }
            Ask::Rename(item) => self.finish_rename(item, text),
            Ask::Undo(number) => {
                self.window.invoke_close_prompt();
                transfer::undo(&self.core, number);
            }
            Ask::Transfer(items, moving, dir) => {
                self.window.invoke_close_prompt();
                self.transfer(items, moving, dir);
            }
            Ask::Tag(items, before) => {
                self.window.invoke_close_prompt();
                if transfer::save_tags(&self.core, &items, &before, text) {
                    self.show_tags();
                    self.show_selection();
                    self.index_changed();
                }
            }
            Ask::Basket(new) => self.name_basket(new, text),
            Ask::Discard(name) => {
                self.window.invoke_close_prompt();
                self.core.with_baskets(|b| {
                    if b.here().name == name {
                        b.discard();
                    }
                });
                self.show_basket(false);
            }
            Ask::Forget(name) => {
                self.window.invoke_close_prompt();
                self.change_saved(|list, _| list.retain(|s| s.name != name));
            }
            Ask::Save => {
                if text.trim().is_empty() {
                    self.window.set_prompt_error("Type a name".into());
                    self.state.borrow_mut().ask = Some(Ask::Save);
                    return;
                }
                self.window.invoke_close_prompt();
                self.save(text);
            }
        }
    }

    fn finish_rename(&self, item: Box<Item>, new_name: &str) {
        let Some(target) = item.target().filter(|_| new_name != item.name) else {
            return self.window.invoke_close_prompt();
        };
        let number = self.state.borrow().ask_number;
        let new_name = new_name.to_string();
        let core = self.core.clone();
        self.core.run_user_job("rename", move || {
            let result = transfer::rename(&core, target, new_name).map_err(|e| e.to_string());
            on_ui(move |app| {
                // The window can be gone by now; a failure still has to be told.
                let Some(d) = app.deep_ui() else {
                    if let Err(e) = result {
                        core.tell("Renaming did not work", &e);
                    }
                    return;
                };
                let current = d.state.borrow().ask_number == number && d.window.get_prompt_open();
                match result {
                    Ok(()) => {
                        if current {
                            d.window.invoke_close_prompt();
                        }
                        d.index_changed();
                    }
                    // Stay, so that the name can be corrected.
                    Err(e) if current => {
                        d.state.borrow_mut().ask = Some(Ask::Rename(item));
                        d.window.set_prompt_error(e.into());
                    }
                    Err(e) => core.tell("Renaming did not work", &e),
                }
            });
        });
    }

    fn save(&self, name: &str) {
        let query = self.window.get_query();
        self.change_saved(|list, scope| query::remember(list, name, scope, &query));
    }

    fn change_saved(&self, change: impl FnOnce(&mut Vec<query::Saved>, &str)) {
        let path = self.saved_path();
        let list = {
            let mut s = self.state.borrow_mut();
            // Never write over searches that were not read.
            if s.saved_unread {
                match query::read_saved(&path) {
                    Ok(saved) => (s.saved, s.saved_unread) = (saved, false),
                    Err(e) => return self.core.tell("The search was not saved", &e.to_string()),
                }
            }
            let scope = s.scope.clone().unwrap_or_default();
            change(&mut s.saved, &scope);
            s.saved.clone()
        };
        self.show_chips();
        let core = self.core.clone();
        self.core.run("save search", move || {
            if let Err(e) = query::write_saved(&path, &list) {
                core.tell("The search could not be saved", &e.to_string());
            }
        });
    }

    /// `x` and `y` are logical window coordinates.
    pub(super) fn context_menu(&self, row: usize, x: f32, y: f32) {
        if self.state.borrow().menu_open {
            return;
        }
        let Some(clicked) = self.one(row) else { return };
        let Some(path) = clicked.path().cloned() else { return };
        let mut paths = vec![path.clone()];
        let group = {
            let s = self.rows.selection.borrow();
            s.contains(row) && (2..=MENU_MAX).contains(&s.count())
        };
        if group {
            let Some(items) = self.gather(row, MENU_MAX) else { return };
            let all: Vec<_> = items.iter().filter_map(|i| i.path().cloned()).collect();
            // Windows offers one menu only for items of the same folder.
            if all.iter().all(|p| p.parent() == path.parent()) {
                paths = all;
            }
        }
        let scale = self.window.window().scale_factor();
        let origin = self.window.window().with_winit_window(|w| w.inner_position().ok()).flatten();
        let point = origin.map(|o| (o.x + (x * scale) as i32, o.y + (y * scale) as i32));
        let Some(point) = point.or_else(window::cursor) else { return };
        self.state.borrow_mut().menu_open = true;
        let owner = self.hwnd();
        let core = self.core.clone();
        self.core.run_user_job("menu", move || {
            let outcome = context_menu::show(&paths, point, owner, false);
            if let Err(e) = &outcome {
                core.tell("The Windows menu could not be shown", &e.to_string());
            }
            on_ui(move |app| {
                let Some(d) = app.deep_ui() else { return };
                d.state.borrow_mut().menu_open = false;
                if !d.is_open() {
                    return;
                }
                match outcome {
                    Ok(MenuOutcome::Rename) => {
                        window::activate(owner);
                        d.start_rename(clicked);
                    }
                    Ok(MenuOutcome::Invoked) => d.index_changed(),
                    _ => {
                        window::activate(owner);
                    }
                }
            });
        });
    }
}

/// Shown at the top right of the open window until the next result list.
fn said(text: String) {
    on_ui(move |app| {
        if let Some(d) = app.deep_ui() {
            d.window.set_summary(text.into());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_baskets_fits_the_current_one() {
        let labels = |all: &[(&str, usize)], current| {
            let all: Vec<_> = all.iter().map(|(n, c)| (n.to_string(), *c)).collect();
            basket_menu(&all, current).into_iter().map(|e| e.0).collect::<Vec<_>>().join("|")
        };
        assert_eq!(labels(&[("", 0)], 0), "Without a name (0)|New basket…");
        assert_eq!(
            labels(&[("", 1_200), ("Printer", 3)], 0),
            "Without a name (1,200)|Printer (3)|New basket…|Name this basket…|Empty this basket…"
        );
        assert!(labels(&[("", 0), ("Printer", 0)], 1).ends_with("|Rename this basket…|Delete this basket…"));
        assert_eq!(short_name("Für den Drucker im Büro"), "Für den Drucker im…");
        assert_eq!(short_name("Printer"), "Printer");
    }

    #[test]
    fn rename_selects_up_to_the_extension() {
        assert_eq!(stem_end("report.final.pdf", false), 12);
        assert_eq!(stem_end("v1.2", true), 4);
        assert_eq!(stem_end(".gitignore", false), 10);
        assert_eq!(stem_end("Makefile", false), 8);
    }
}
