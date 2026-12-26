//! What can be done with the selected rows: open, reveal, the Windows menu, clipboard, Recycle Bin,
//! rename and saving the search.
use search_core::text;
use slint::winit_030::WinitWindowAccessor;
use slint::ComponentHandle;
use slint::{ModelRc, VecModel};
use std::path::PathBuf;
use std::rc::Rc;
use windows_platform::input::window;
use windows_platform::shell::actions::{execute, Action};
use windows_platform::shell::context_menu::{self, MenuOutcome};
use windows_platform::shell::pick;

use super::{query, Deep};
use crate::app::{on_ui, App};
use crate::exec::{self, Context, Open};
use crate::item::Item;
use crate::ticks::let_go;
use crate::transfer::{self, targets, CHOOSE};
use crate::{format, Modifiers, Prompt};

/// Opening more than this asks first.
const ASK_ABOVE: usize = 10;
/// Tags are looked at one item after the other.
const TAG_MAX: usize = 1_000;
/// Tags in the list to choose from; the others are typed, `tag:name`.
const TAG_ROWS: usize = 14;
const ANY_TAG: &str = "Any tag";
const OPEN_MAX: usize = 100;
const ACT_MAX: usize = 10_000;
/// Items the Windows menu is asked for at most.
const MENU_MAX: usize = 100;

pub enum Ask {
    Open(Vec<Item>, Open),
    Delete(Vec<Item>),
    Rename(Box<Item>),
    /// Copy or move (true) to this folder.
    Transfer(Vec<Item>, bool, PathBuf),
    /// Give tags. The names are those that all of the items have now.
    Tag(Vec<Item>, Vec<String>),
    Save,
    /// Remove the saved search of this name.
    Forget(String),
}

/// `report.final.pdf` selects `report.final`; folders and dot files select everything.
fn stem_end(name: &str, is_dir: bool) -> usize {
    match name.rfind('.') {
        Some(i) if i > 0 && !is_dir => i,
        _ => name.len(),
    }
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
                if let Some(item) = self.one(row) {
                    self.start_rename(item);
                }
                return;
            }
            "delete" => return self.start_delete(row),
            "tag" => return self.start_tags(row),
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
        self.ask(prompt, "", 0, Ask::Delete(items));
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
        } else {
            let known = self.core.with_history(|h| h.destinations.clone());
            if known.is_empty() {
                return self.choose_folder(id == "move-to");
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
            _ if entry == CHOOSE => self.choose_folder(id == "move-to"),
            _ => self.start_transfer(id == "move-to", entry.into()),
        }
    }

    fn choose_folder(self: &Rc<Self>, moving: bool) {
        // Taken now: the list may be made again while the dialog is open.
        let Some(items) = self.gather(self.current_row(), ACT_MAX) else { return };
        let owner = self.hwnd();
        let core = self.core.clone();
        self.core.run_user_job("choose folder", move || match pick::folder(owner) {
            Ok(Some(dir)) => on_ui(move |app| {
                if let Some(d) = app.deep_ui() {
                    window::activate(owner);
                    d.transfer(items, moving, dir);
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
    pub(super) fn drag(&self, row: usize) {
        let Some(items) = self.gather(row, transfer::DRAG_MAX) else { return };
        let before = |app: &App| {
            if let Some(d) = app.deep_ui() {
                let_go(d.window.window());
            }
        };
        transfer::drag_out(&self.core, items, self.hwnd(), false, before, |_, _| {});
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
            Ask::Delete(items) => {
                self.window.invoke_close_prompt();
                let core = self.core.clone();
                self.core.run_user_job("delete", move || {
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
            let result = execute(&Action::Rename { new_name }, &[target], 0).map_err(|e| e.to_string());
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
                    Ok(_) => {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_selects_up_to_the_extension() {
        assert_eq!(stem_end("report.final.pdf", false), 12);
        assert_eq!(stem_end("v1.2", true), 4);
        assert_eq!(stem_end(".gitignore", false), 10);
        assert_eq!(stem_end("Makefile", false), 8);
    }
}
