//! The folder the user is in, above the results: arrow up on the first row, or Ctrl held and Shift
//! tapped twice. What is typed picks what to do with it (`terminal`, `code`).
use launcher_core::commands::CommandId;
use launcher_core::settings::CustomAction;
use search_core::text::fold;
use std::path::PathBuf;
use windows_platform::events::TypeHost;
use windows_platform::input::window;

use crate::app::{on_ui, App};
use crate::exec;
use crate::item::{Item, Kind};
use crate::overlay::{Mode, Overlay, Panel, State};
use crate::places;
use crate::search;

const BADGE: &str = "This folder";
/// Actions shown at once.
const MOST: usize = 3;
/// One letter fits too much.
const LEAST_LETTERS: usize = 2;

/// Words, the action in `exec::choices` or a command, and what the hint calls it. Of two that fit
/// equally well the first one goes first.
const WORDS: [(&[&str], &str, &str); 9] = [
    (&["terminal"], "terminal", "Terminal here"),
    (&["code", "vscode", "vs code"], "vs-code", "VS Code here"),
    (&["cmd"], "cmd", "Cmd here"),
    (&["powershell"], "powershell", "PowerShell here"),
    (&["new window"], "new-window", "New window"),
    (&["copy path"], "copy-path", "Copy path"),
    (&["properties"], "properties", "Properties"),
    (&["bring files here"], "gather", "Bring files here"),
    (&["find duplicates", "duplicates"], "copies", "Find duplicates"),
];

/// An action that fits the text: its id, and what the hint calls it.
#[derive(Debug, PartialEq)]
struct Fit {
    id: String,
    hint: String,
}

/// 0: the whole name. 1: its beginning. `inside`, 2: the beginning of a later word.
fn rank(typed: &str, name: &str, inside: bool) -> Option<u8> {
    match name.strip_prefix(typed) {
        Some("") => Some(0),
        Some(_) => Some(1),
        None => (inside && name.split_whitespace().any(|word| word.starts_with(typed))).then_some(2),
    }
}

/// The actions whose name was typed or begun, best first.
fn fitting(text: &str, own: &[CustomAction]) -> Vec<Fit> {
    let folded = fold(text.trim());
    let typed = folded.split_whitespace().collect::<Vec<_>>().join(" ");
    if typed.chars().count() < LEAST_LETTERS {
        return Vec::new();
    }
    let known = WORDS.iter().filter_map(|(words, id, hint)| {
        let rank = words.iter().filter_map(|w| rank(&typed, w, false)).min()?;
        Some((rank, Fit { id: (*id).into(), hint: (*hint).into() }))
    });
    // The user chose these names, so any word of them counts.
    let own = own.iter().enumerate().filter(|(_, a)| a.enabled).filter_map(|(i, a)| {
        let rank = rank(&typed, &fold(&a.title), true)?;
        Some((rank, Fit { id: format!("custom:{i}"), hint: a.title.clone() }))
    });
    let mut found: Vec<(u8, Fit)> = known.chain(own).collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, fit)| fit).collect()
}

impl State {
    /// The search is about files, in a window where a folder can be worked with.
    fn takes_here(&self) -> bool {
        let dialog = self.host.is_some_and(|h| h.host == TypeHost::FileDialog);
        matches!(self.mode, Mode::Search) && self.places.is_none() && !self.other_list && !dialog
    }

    /// The folder that is searched: the one chosen with Tab, or the one on screen.
    fn here_path(&self) -> Option<&str> {
        self.scope.as_deref().or(self.folder.as_deref()).filter(|_| self.takes_here())
    }

    /// Puts these rows above the results, in place of others like them.
    fn put_here(&mut self, rows: Vec<Item>) {
        self.drop_here();
        self.here = rows.len();
        self.items.splice(0..0, rows);
        self.keep_ticks();
    }

    /// Only the results again.
    fn drop_here(&mut self) {
        let here = std::mem::take(&mut self.here).min(self.items.len());
        self.items.drain(..here);
        (self.up, self.moved, self.select) = (false, false, None);
        self.keep_ticks();
    }

    /// Other results below the rows of this folder. Gives the row to select, if not just the first:
    /// `selection` is the one now, `select` one of the results.
    pub fn renew_items(
        &mut self,
        results: Vec<Item>,
        selection: usize,
        select: Option<usize>,
    ) -> Option<usize> {
        if !matches!(self.mode, Mode::Search) {
            self.here = 0;
        }
        let here = self.here;
        self.items.truncate(here);
        self.items.extend(results);
        self.keep_ticks();
        match select {
            _ if selection < here => Some(selection),
            Some(row) => Some(row + here),
            None => (here > 0).then_some(here),
        }
    }
}

impl App {
    /// The folder the user is in, as a result. `None`: This PC, Home, a file dialog, or not known yet.
    fn this_folder<W: Panel>(&self, o: &Overlay<W>) -> Option<Item> {
        let mut path = o.state.borrow().here_path()?.trim_end_matches('\\').to_string();
        let name = places::title_of(&self.core, &path);
        let id = self.core.engine.lookup(&path).map(|hit| hit.id);
        let parent = path.rsplit_once('\\').map(|(parent, _)| parent.to_string()).unwrap_or_default();
        if places::is_drive_path(&path) {
            path.push('\\');
        }
        let kind = Kind::Path { path: PathBuf::from(path), id, is_dir: true };
        Some(Item { badge: BADGE, ..Item::new(kind, name, parent) })
    }

    /// What was typed, as rows that do it with this folder, and what the hint calls each. Best first.
    fn actions_here<W: Panel>(&self, o: &Overlay<W>) -> Vec<(Item, String)> {
        let settings = self.core.settings();
        let fits = fitting(&o.window.text(), &settings.actions);
        // Asked for with every key, so nothing more is done for most of them.
        if fits.is_empty() {
            return Vec::new();
        }
        let Some(folder) = self.this_folder(o) else { return Vec::new() };
        let place = folder.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let choices = exec::choices(&self.core, &folder, &o.context());
        let disabled = settings.disabled_commands();
        let command = |id| (!disabled.contains(&id)).then(|| search::builtin(id, None, Some(&place)));
        let row = |id: &str| match id {
            "cmd" => command(CommandId::Cmd),
            "powershell" => command(CommandId::PowerShell),
            // Only what this folder has: VS Code may not be installed, a drive has fewer.
            _ => choices.iter().find(|c| c.id == id).map(|c| {
                let act = Kind::Act { folder: Box::new(folder.clone()), id: id.into(), icon: c.icon };
                Item::new(act, c.label.as_str(), place.as_str())
            }),
        };
        fits.into_iter()
            .filter_map(|fit| Some((Item { badge: BADGE, ..row(&fit.id)? }, fit.hint)))
            .take(MOST)
            .collect()
    }

    /// The hint beside the text, there only while arrow up has something that fits it.
    pub fn renew_hint<W: Panel>(&self, o: &Overlay<W>) {
        let here = o.state.borrow().here;
        let hint = if here > 0 { None } else { self.actions_here(o).into_iter().next() };
        o.window.here(here, hint.as_ref().map_or("", |(_, hint)| hint.as_str()));
    }

    /// Arrow up on the first row, or a click on the hint. False: there is no folder.
    pub fn show_here<W: Panel>(&self, o: &Overlay<W>) -> bool {
        {
            let mut s = o.state.borrow_mut();
            let unknown = s.host.is_some() && s.folder.is_none() && s.scope.is_none() && !s.folder_known;
            if unknown && s.takes_here() {
                // Explorer is about to say it: `answered` goes on.
                s.up = true;
                return true;
            }
        }
        let Some(folder) = self.this_folder(o) else { return false };
        let mut rows: Vec<Item> = self.actions_here(o).into_iter().map(|(row, _)| row).collect();
        if rows.is_empty() {
            rows.push(folder);
        }
        // The best one next to the results.
        rows.reverse();
        let last = rows.len() - 1;
        o.state.borrow_mut().put_here(rows);
        self.draw_here(o, last);
        true
    }

    /// Arrow down or Esc: the results as they were.
    pub fn leave_here<W: Panel>(&self, o: &Overlay<W>) {
        o.state.borrow_mut().drop_here();
        self.draw_here(o, 0);
    }

    /// The Explorer bar is not resized here: this runs in handlers of Slint, and the bar follows
    /// `wanted-height` by itself.
    fn draw_here<W: Panel>(&self, o: &Overlay<W>, select: usize) {
        o.redraw(self);
        o.window.updated(select, false);
        self.renew_hint(o);
        o.refresh_status(self);
        if W::SURFACE == search::Surface::Launcher {
            self.renew_preview();
        }
    }

    /// This folder with its action menu open.
    pub fn show_here_menu<W: Panel>(&self, o: &Overlay<W>) {
        let Some(folder) = self.this_folder(o) else { return };
        {
            let mut s = o.state.borrow_mut();
            s.untick();
            s.put_here(vec![folder]);
        }
        self.draw_here(o, 0);
        self.fill_actions(o, 0);
        o.window.open_offer();
    }

    /// Ctrl held and Shift tapped twice: the menu of the folder that is in front, if there is one.
    pub fn folder_menu(&self) {
        let front = window::foreground();
        if self.launcher.is_visible() && front == self.launcher.hwnd() {
            return self.show_here_menu(&self.launcher);
        }
        if self.bar.is_visible() && front == self.bar.hwnd() {
            return self.show_here_menu(&self.bar);
        }
        let Some(target) = window::folder_in_front() else { return };
        let core = self.core.clone();
        self.core.run("folder", move || {
            let Some(folder) = search::host_folder(&core, target) else { return };
            on_ui(move |app| {
                // The user may have gone on meanwhile.
                if window::foreground() == target.top {
                    app.open_bar("", target, Some(folder));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_platform::events::TypeTarget;

    fn own(title: &str) -> CustomAction {
        CustomAction { title: title.into(), program: "x.exe".into(), ..Default::default() }
    }

    fn ids(text: &str, own: &[CustomAction]) -> String {
        fitting(text, own).iter().map(|f| f.id.as_str()).collect::<Vec<_>>().join(" ")
    }

    fn item(name: &str) -> Item {
        Item::new(Kind::Path { path: format!("D:\\{name}").into(), id: None, is_dir: true }, name, "D:")
    }

    fn state() -> State {
        State {
            items: vec![item("a"), item("b")],
            host: Some(TypeTarget { host: TypeHost::Explorer, top: 1, list: 0 }),
            folder: Some(r"E:\".into()),
            folder_known: true,
            ..State::default()
        }
    }

    fn names(s: &State) -> String {
        s.items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn words_that_mean_this_folder() {
        for (text, id) in [
            ("terminal", "terminal"),
            ("TERM", "terminal"),
            (" te ", "terminal"),
            ("code", "vs-code"),
            ("vscode", "vs-code"),
            ("vs  co", "vs-code"),
            ("cmd", "cmd"),
            ("power", "powershell"),
            ("new win", "new-window"),
            ("copy path", "copy-path"),
            ("prop", "properties"),
            ("bring files here", "gather"),
            ("dupl", "copies"),
        ] {
            assert_eq!(ids(text, &[]), id, "{text}");
        }
        for text in ["", "t", "c", "terminal.txt", "terminals", "path", "here", "encode", "code review"] {
            assert_eq!(ids(text, &[]), "", "{text}");
        }
        assert_eq!(ids("co", &[]), "vs-code copy-path", "in the order of the table");
    }

    #[test]
    fn own_actions_by_name() {
        let mut off = own("Terminal of mine");
        off.enabled = false;
        let own = [own("Open in Sublime Text"), off, own("Code"), own("TÉST termite")];
        assert_eq!(ids("open", &own), "custom:0");
        assert_eq!(ids("subl", &own), "custom:0", "any word of the name");
        assert_eq!(ids("code", &own), "vs-code custom:2");
        assert_eq!(ids("cod", &own), "vs-code custom:2");
        assert_eq!(ids("term", &own), "terminal custom:3", "switched off is not offered");
        assert_eq!(ids("tést", &own), "custom:3", "upper and lower case are the same");
        assert_eq!(fitting("subl", &own)[0].hint, "Open in Sublime Text");
        let exact = [self::own("co")];
        assert_eq!(ids("co", &exact), "custom:0 vs-code copy-path", "the whole name goes first");
    }

    #[test]
    fn rows_of_this_folder_come_and_go() {
        let mut s = state();
        s.put_here(vec![item("second"), item("best")]);
        assert_eq!((names(&s).as_str(), s.here), ("second best a b", 2));
        assert!(!s.tickable(1) && s.tickable(2), "only results are selected with a box");
        s.put_here(vec![item("folder")]);
        assert_eq!((names(&s).as_str(), s.here), ("folder a b", 1), "in place of the others");
        s.drop_here();
        assert_eq!((names(&s).as_str(), s.here), ("a b", 0), "the results as they were");
        s.drop_here();
        assert_eq!(names(&s), "a b");
    }

    #[test]
    fn more_results_leave_this_folder_where_it_is() {
        let mut s = state();
        assert_eq!(s.renew_items(vec![item("c")], 0, None), None);
        s.put_here(vec![item("second"), item("best")]);
        let more = || vec![item("c"), item("d")];
        assert_eq!(s.renew_items(more(), 1, None), Some(1), "the selected action stays selected");
        assert_eq!(names(&s), "second best c d");
        assert_eq!(s.renew_items(more(), 3, Some(1)), Some(3), "and so does a result");
        assert_eq!(s.renew_items(more(), 3, None), Some(2), "or the first one is");
        s.mode = Mode::Rename { item: Box::new(item("a")), query: String::new() };
        assert_eq!(s.renew_items(vec![item("prompt")], 1, None), None);
        assert_eq!((names(&s).as_str(), s.here), ("prompt", 0), "a prompt is alone");
    }

    #[test]
    fn where_there_is_a_folder() {
        let mut s = state();
        assert_eq!(s.here_path(), Some(r"E:\"), "the root of a drive too");
        s.scope = Some(r"D:\Work".into());
        assert_eq!(s.here_path(), Some(r"D:\Work"), "chosen with Tab");
        s.places = Some(String::new());
        assert_eq!(s.here_path(), None, "not in the list of places");
        let desktop = TypeTarget { host: TypeHost::Desktop, top: 1, list: 0 };
        let mut s = State { host: Some(desktop), ..state() };
        assert!(s.here_path().is_some());
        s.host = Some(TypeTarget { host: TypeHost::FileDialog, ..desktop });
        assert_eq!(s.here_path(), None, "a file dialog is for choosing a file");
        let nowhere = State { folder: None, ..state() };
        assert_eq!(nowhere.here_path(), None, "This PC");
    }
}
