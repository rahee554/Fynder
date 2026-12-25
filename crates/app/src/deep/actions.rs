//! What can be done with the selected rows: open, reveal, the Windows menu, clipboard, Recycle Bin,
//! rename and saving the search.
use slint::winit_030::WinitWindowAccessor;
use slint::ComponentHandle;
use std::rc::Rc;
use windows_platform::input::window;
use windows_platform::shell::actions::{execute, Action, Target};
use windows_platform::shell::context_menu::{self, MenuOutcome};

use super::{query, Deep};
use crate::app::on_ui;
use crate::exec::{self, Context, Open};
use crate::item::Item;
use crate::{format, Modifiers, Prompt};

/// Opening more than this asks first.
const ASK_ABOVE: usize = 10;
const OPEN_MAX: usize = 100;
const ACT_MAX: usize = 10_000;
/// Items the Windows menu is asked for at most.
const MENU_MAX: usize = 100;

pub enum Ask {
    Open(Vec<Item>, Open),
    Delete(Vec<Item>),
    Rename(Box<Item>),
    Save,
    /// Remove the saved search of this name.
    Forget(String),
}

fn targets(items: &[Item]) -> Vec<Target> {
    items.iter().filter_map(Item::target).collect()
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
            (true, false) => Open::Reveal,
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
