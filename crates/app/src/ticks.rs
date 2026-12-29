//! Ticked rows in the launcher and the Explorer bar, and what is done with all of them at once.
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{LogicalPosition, Model};
use std::path::PathBuf;
use windows_platform::events::TypeHost;
use windows_platform::input::window;
use windows_platform::shell::actions::{execute, Action};
use windows_platform::shell::drag::Button;
use windows_platform::shell::pick;

use crate::app::{on_ui, App};
use crate::exec::{self, entry, Context, Open};
use crate::format;
use crate::item::{Item, Kind};
use crate::overlay::{Mode, Overlay, Panel, State};
use crate::search::Message;
use crate::transfer::{self, CHOOSE};
use crate::{ActionItem, IconName, Modifiers};

/// Opening more than this asks first.
const ASK_ABOVE: usize = 10;

/// What the action panel is about when it is not one row.
#[derive(Clone, Default)]
pub struct Many {
    items: Vec<Item>,
    /// For the list of folders: move, not copy.
    moving: bool,
    folders: Vec<String>,
}

/// Files and folders. A drive can not be moved or tagged.
fn can_tick(item: &Item) -> bool {
    matches!(item.kind, Kind::Path { .. }) && !item.is_drive()
}

impl State {
    /// In a file dialog a result goes into the dialog, one at a time.
    pub fn has_boxes(&self) -> bool {
        self.host.is_none_or(|h| h.host != TypeHost::FileDialog)
    }

    pub fn tickable(&self, index: usize) -> bool {
        self.has_boxes()
            && matches!(self.mode, Mode::Search)
            && index >= self.here
            && self.items.get(index).is_some_and(can_tick)
    }

    pub fn is_ticked(&self, index: usize) -> bool {
        !self.ticked.is_empty()
            && index >= self.here
            && self.items.get(index).is_some_and(|i| self.ticked.contains(&i.key()))
    }

    pub fn ticked_items(&self) -> Vec<Item> {
        (0..self.items.len()).filter(|&i| self.is_ticked(i)).map(|i| self.items[i].clone()).collect()
    }

    /// `toggle` this row, `extend` from the anchor to it, `anchor`: a range may begin here, `all`,
    /// `none`: the cursor is here and nothing is ticked.
    fn tick(&mut self, index: usize, how: &str) {
        let Some(key) = self.items.get(index).map(Item::key) else { return };
        let anchor = Some(key.clone());
        match how {
            "toggle" if self.tickable(index) => {
                if !self.ticked.remove(&key) {
                    self.ticked.insert(key);
                }
                (self.anchor_row, self.anchor_key) = (index, anchor);
            }
            "extend" => {
                let (from, to) = (self.anchor_row.min(index), self.anchor_row.max(index));
                self.ticked = self.keys(from..=to);
            }
            "all" => self.ticked = self.keys(0..=self.items.len().saturating_sub(1)),
            "anchor" if self.ticked.is_empty() => (self.anchor_row, self.anchor_key) = (index, anchor),
            "none" => {
                self.ticked.clear();
                (self.anchor_row, self.anchor_key) = (index, anchor);
            }
            _ => {}
        }
    }

    fn keys(&self, range: std::ops::RangeInclusive<usize>) -> std::collections::HashSet<String> {
        range.filter(|&i| self.tickable(i)).map(|i| self.items[i].key()).collect()
    }

    /// Another text or list: nothing that is no longer on screen may stay ticked.
    pub fn untick(&mut self) {
        self.ticked.clear();
        (self.anchor_row, self.anchor_key) = (0, None);
        self.many = None;
    }

    /// The same list was made again.
    pub fn keep_ticks(&mut self) {
        if let Some(key) = &self.anchor_key {
            self.anchor_row = self.items.iter().position(|i| i.key() == *key).unwrap_or(0);
        }
        if !self.ticked.is_empty() {
            let there = self.keys(0..=self.items.len().saturating_sub(1));
            self.ticked.retain(|k| there.contains(k));
        }
    }
}

impl<W: Panel> Overlay<W> {
    /// Draws the boxes as the state has them.
    pub fn show_ticks(&self) {
        let state = self.state.borrow();
        let rows = self.rows_model();
        for i in 0..rows.row_count() {
            let Some(mut row) = rows.row_data(i) else { continue };
            let now = (state.tickable(i), state.is_ticked(i));
            if (row.tickable, row.ticked) != now {
                (row.tickable, row.ticked) = now;
                rows.set_row_data(i, row);
            }
        }
        self.window.ticks(state.ticked.len(), state.has_boxes());
    }
}

impl App {
    pub fn tick<W: Panel>(&self, o: &Overlay<W>, index: usize, how: &str) {
        let stale = {
            let mut s = o.state.borrow_mut();
            // The rows may be about to change below the mouse.
            if s.other_list {
                return;
            }
            s.tick(index, how);
            // An open action panel was about the rows that were ticked before.
            s.many.take()
        };
        if stale.is_some() {
            o.window.close_offer();
        }
        o.show_ticks();
    }

    /// The ticked rows, or this one. Empty: nothing that can be copied, moved or tagged.
    fn meant<W: Panel>(&self, o: &Overlay<W>, index: usize) -> Vec<Item> {
        let ticked = o.state.borrow().ticked_items();
        if ticked.is_empty() {
            self.settled(o, index).filter(can_tick).into_iter().collect()
        } else {
            ticked
        }
    }

    /// The action panel for the ticked rows. False: nothing is ticked.
    pub fn offer_many<W: Panel>(&self, o: &Overlay<W>) -> bool {
        let items = o.state.borrow().ticked_items();
        if items.is_empty() {
            return false;
        }
        use IconName as I;
        let group = |item: ActionItem| ActionItem { divider: true, ..item };
        let choices = vec![
            entry("many:open", "Open", I::Open, "Enter"),
            entry("many:reveal", "Show in folder", I::Folder, "Shift+Enter"),
            group(entry("many:copy-to", "Copy to…", I::Copy, "Alt+C")),
            entry("many:move-to", "Move to…", I::Folder, "Alt+M"),
            entry("many:tags", "Tags…", I::Tag, "Alt+T"),
            group(entry("many:copy", "Copy", I::Copy, "")),
            entry("many:cut", "Cut", I::Cut, ""),
            entry("many:copy-path", "Copy paths", I::Copy, "Ctrl+Shift+C"),
            ActionItem { danger: true, ..group(entry("many:recycle", "Move to Recycle Bin", I::Trash, "")) },
        ];
        o.window.offer(&transfer::title(&items), choices);
        let mut s = o.state.borrow_mut();
        (s.confirm, s.subject) = (None, None);
        s.many = Some(Many { items, ..Default::default() });
        true
    }

    /// Alt+C, Alt+M, Alt+T and the keys for all ticked rows.
    pub fn many_key<W: Panel>(&self, o: &Overlay<W>, index: usize, id: &str) {
        let items = self.meant(o, index);
        if !items.is_empty() && o.state.borrow().has_boxes() {
            o.state.borrow_mut().many = Some(Many { items, ..Default::default() });
            self.choose_many(o, &format!("many:{id}"));
        }
    }

    /// Enter with ticked rows.
    pub fn activate_ticked<W: Panel>(&self, o: &Overlay<W>, mods: Modifiers) {
        self.many_key(o, 0, if mods.shift { "reveal" } else { "open" });
    }

    fn ask_many<W: Panel>(
        &self,
        o: &Overlay<W>,
        title: &str,
        label: &str,
        icon: IconName,
        id: &str,
        many: Many,
    ) {
        let danger = id.contains("recycle");
        let go = ActionItem { danger, ..entry(id, label, icon, "") };
        o.window.offer(title, vec![entry("cancel", "Cancel", IconName::Close, "Esc"), go]);
        o.state.borrow_mut().many = Some(many);
        o.window.open_offer();
    }

    /// An entry of a panel that is about several rows. False: the panel is about something else.
    pub fn choose_many<W: Panel>(&self, o: &Overlay<W>, id: &str) -> bool {
        let Some(many) = o.state.borrow_mut().many.take() else { return false };
        let items = many.items.clone();
        let title = transfer::title(&items);
        let verb = if many.moving { "Move" } else { "Copy" };
        match id {
            "many:open" | "many:reveal" if items.len() > ASK_ABOVE => {
                let what = if id == "many:open" { "Open" } else { "Show" };
                self.ask_many(
                    o,
                    &format!("{what} {title}?"),
                    what,
                    IconName::Open,
                    &format!("{id}-now"),
                    many,
                );
            }
            "many:open" | "many:open-now" => self.open_many(o, items, Open::Default),
            "many:reveal" | "many:reveal-now" => self.open_many(o, items, Open::Reveal),
            "many:copy-to" | "many:move-to" => {
                let moving = id == "many:move-to";
                let folders = self.core.with_history(|h| h.destinations.clone());
                if folders.is_empty() {
                    self.choose_folder(o, items, moving);
                    return true;
                }
                let mut list: Vec<ActionItem> = folders
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let drive = f.get(..2).filter(|d| d.ends_with(':')).unwrap_or_default();
                        entry(&format!("to:{i}"), format::folder_name(f), IconName::Folder, drive)
                    })
                    .collect();
                list.push(ActionItem { divider: true, ..entry("to:choose", CHOOSE, IconName::Open, "") });
                o.window.offer(&format!("{} {title} to", if moving { "Move" } else { "Copy" }), list);
                o.state.borrow_mut().many = Some(Many { items, moving, folders });
                o.window.open_offer();
            }
            "to:choose" => self.choose_folder(o, items, many.moving),
            // One wrong key could send files there, so it asks first and names the whole path.
            _ if id.starts_with("to:") => {
                let at = id[3..].parse::<usize>().ok();
                let Some(folder) = at.and_then(|i| many.folders.get(i).cloned()) else { return true };
                let many = Many { folders: vec![folder.clone()], ..many };
                self.ask_many(o, &format!("{verb} {title} to"), &folder, IconName::Folder, "many:go", many);
            }
            "many:go" => {
                let Some(folder) = many.folders.first() else { return true };
                self.dismiss(o, true);
                self.transfer(items, many.moving, folder.into());
            }
            "many:tags" => self.start_tags(o, items),
            "many:recycle" => {
                let title = format!("Move {title} to the Recycle Bin?");
                self.ask_many(o, &title, "Move to Recycle Bin", IconName::Trash, "many:recycle-now", many);
            }
            "many:copy" => self.run_many(o, items, Action::CopyFiles),
            "many:cut" => self.run_many(o, items, Action::CutFiles),
            "many:copy-path" => self.run_many(o, items, Action::CopyPath),
            "many:recycle-now" => self.run_many(o, items, Action::Recycle),
            _ => {}
        }
        true
    }

    fn open_many<W: Panel>(&self, o: &Overlay<W>, items: Vec<Item>, how: Open) {
        // Each in a window of its own, not one after the other in the window below.
        let context = Context { host: None, ..o.context() };
        self.dismiss(o, false);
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

    fn run_many<W: Panel>(&self, o: &Overlay<W>, items: Vec<Item>, action: Action) {
        self.dismiss(o, true);
        let core = self.core.clone();
        self.core.run_user_job("action", move || {
            if let Err(e) = execute(&action, &transfer::targets(&items), 0) {
                core.tell("That did not work", &e.to_string());
            }
        });
    }

    fn choose_folder<W: Panel>(&self, o: &Overlay<W>, items: Vec<Item>, moving: bool) {
        self.dismiss(o, false);
        let core = self.core.clone();
        self.core.run_user_job("choose folder", move || match pick::folder(0) {
            Ok(Some(dir)) => on_ui(move |app| app.transfer(items, moving, dir)),
            Ok(None) => {}
            Err(e) => core.tell("The folder could not be chosen", &e.message()),
        });
    }

    fn transfer(&self, items: Vec<Item>, moving: bool, dir: PathBuf) {
        if !transfer::start(&self.core, items, moving, dir) {
            self.core.tell("Nothing to move", "Everything selected is already in that folder.");
        }
    }

    // ---- tags ---------------------------------------------------------------------------------

    fn start_tags<W: Panel>(&self, o: &Overlay<W>, items: Vec<Item>) {
        let before = transfer::common_tags(&self.core, &items);
        let entry = transfer::tags_entry(&before);
        {
            let mut s = o.state.borrow_mut();
            s.untick();
            s.mode = Mode::Tags { items, before, query: o.window.text().into() };
        }
        o.window.set_text(&entry, false);
        self.show_tag_prompt(o, &entry);
    }

    /// The one row while tags are typed.
    pub fn show_tag_prompt<W: Panel>(&self, o: &Overlay<W>, text: &str) {
        let Mode::Tags { items, before, .. } = o.state.borrow().mode.clone() else { return };
        let title = transfer::title(&items);
        let tags = transfer::typed_tags(text);
        let name = match (tags.is_empty(), before.is_empty()) {
            (false, _) => format!("Tag {title}: {}", tags.join(", ")),
            (true, true) => format!("Type tags for {title}"),
            (true, false) => format!("Remove the tags of {title}"),
        };
        let row = Item::new(Kind::Prompt, name, "Separate several with a comma. tag: and a name finds them");
        self.show_items(o, vec![row], Message::default(), None);
    }

    pub fn finish_tags<W: Panel>(&self, o: &Overlay<W>) {
        let mode = std::mem::take(&mut o.state.borrow_mut().mode);
        if let Mode::Tags { items, before, query } = mode {
            transfer::save_tags(&self.core, &items, &before, &o.window.text());
            o.window.set_text(&query, false);
            self.ask(o);
        }
    }

    // ---- dragging -----------------------------------------------------------------------------

    /// A row is dragged: all ticked ones if it is one of them.
    pub fn drag_row<W: Panel>(&self, o: &Overlay<W>, index: usize, right: bool) {
        let items = {
            let s = o.state.borrow();
            if s.is_ticked(index) {
                s.ticked_items()
            } else {
                s.items.get(index).filter(|i| can_tick(i) && !s.other_list).cloned().into_iter().collect()
            }
        };
        if items.is_empty() {
            return;
        }
        let button = if right { Button::Right } else { Button::Left };
        let before = move |app: &App| {
            let o = W::overlay(app);
            // Losing the keyboard while something is dragged does not close the window.
            o.state.borrow_mut().hold = true;
            let_go(o.window.window(), button);
        };
        let after = |app: &App, dropped| {
            let o = W::overlay(app);
            o.state.borrow_mut().hold = false;
            if !o.is_visible() {
            } else if dropped {
                app.dismiss(o, false);
            } else {
                window::set_cloaked(o.hwnd(), false);
                window::activate(o.hwnd());
            }
        };
        transfer::drag_out(&self.core, items, o.hwnd(), true, button, before, after);
    }
}

/// Windows takes the mouse for the drag, so the window never hears that the button was released.
pub fn let_go(w: &slint::Window, button: Button) {
    let position = LogicalPosition::new(-1.0, -1.0);
    let button = match button {
        Button::Left => PointerEventButton::Left,
        Button::Right => PointerEventButton::Right,
    };
    w.dispatch_event(WindowEvent::PointerReleased { position, button });
    w.dispatch_event(WindowEvent::PointerExited);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_platform::events::TypeTarget;

    fn state() -> State {
        let file = |name: &str| {
            let path = format!("D:\\{name}").into();
            Item::new(Kind::Path { path, id: None, is_dir: false }, name, "D:")
        };
        let calc = Item::new(Kind::Calc { copy: "4".into() }, "4", "");
        let drive = Item::new(Kind::Path { path: "D:\\".into(), id: None, is_dir: true }, "D:", "");
        State { items: vec![file("a"), calc, file("b"), drive, file("c"), file("d")], ..State::default() }
    }

    fn ticked(s: &State) -> Vec<usize> {
        (0..s.items.len()).filter(|&i| s.is_ticked(i)).collect()
    }

    #[test]
    fn ticks_work_as_in_explorer() {
        let mut s = state();
        s.tick(0, "toggle");
        s.tick(4, "toggle");
        assert_eq!(ticked(&s), [0, 4]);
        s.tick(5, "extend");
        assert_eq!(ticked(&s), [4, 5], "a range starts at the last one ticked and replaces the others");
        s.tick(0, "extend");
        assert_eq!(ticked(&s), [0, 2, 4], "sums and drives are left out");
        s.tick(1, "toggle");
        s.tick(3, "toggle");
        assert_eq!(ticked(&s), [0, 2, 4]);
        s.tick(0, "toggle");
        assert_eq!(ticked(&s), [2, 4]);
        s.tick(5, "none");
        assert!(ticked(&s).is_empty());
        s.tick(4, "extend");
        assert_eq!(ticked(&s), [4, 5], "from where the cursor was");
        s.tick(0, "all");
        assert_eq!(ticked(&s), [0, 2, 4, 5]);
    }

    #[test]
    fn only_what_is_on_screen_stays_ticked() {
        let mut s = state();
        s.tick(0, "all");
        s.items.remove(4);
        s.keep_ticks();
        assert_eq!((ticked(&s), s.ticked.len()), (vec![0, 2, 4], 3));
        s.tick(4, "none");
        s.items.remove(0);
        s.keep_ticks();
        s.tick(1, "extend");
        assert_eq!(ticked(&s), [1, 3], "a range starts at the same item, wherever it is now");
        s.untick();
        assert!(ticked(&s).is_empty());
        s.host = Some(TypeTarget { host: TypeHost::FileDialog, top: 0, list: 0 });
        s.tick(0, "all");
        assert!(ticked(&s).is_empty(), "no boxes in a file dialog");
    }
}
