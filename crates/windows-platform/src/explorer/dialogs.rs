//! Quick Switch in standard open/save dialogs. Uses window messages and one Ctrl+L, so every call
//! is bounded; prefer the `ExplorerService` wrappers from the UI thread. Nothing here presses Open or
//! Save.
use super::paths;
use super::pick::{self, Picker};
use super::service::{ExplorerError, Result, Start};
use super::shell_windows::ExplorerWindow;
use super::window::{self, Class, Node};
use crate::events::RawHwnd;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// `cmb13`: the file name combo of open dialogs and old-style dialogs.
const FILE_NAME_COMBO: i32 = 0x47C;
/// `edt1`: the file name edit of the oldest template.
const FILE_NAME_EDIT: i32 = 0x480;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Modern,
    Legacy,
}

fn ancestors(nodes: &[Node], mut at: usize) -> impl Iterator<Item = &Node> {
    std::iter::from_fn(move || {
        at = nodes[at].parent?;
        Some(&nodes[at])
    })
}

/// The breadcrumb toolbar whose caption names the current folder.
fn breadcrumb(nodes: &[Node]) -> Option<usize> {
    (0..nodes.len()).find(|&i| {
        nodes[i].class == "ToolbarWindow32"
            && ancestors(nodes, i).next().is_some_and(|p| p.class == "Breadcrumb Parent")
    })
}

fn file_name_edit(nodes: &[Node]) -> Option<usize> {
    let edits = || (0..nodes.len()).filter(|&i| nodes[i].class == "Edit");
    // Open dialog and old-style dialogs: inside the combo with id cmb13.
    edits()
        .find(|&i| ancestors(nodes, i).any(|a| a.class.starts_with("ComboBox") && a.id == FILE_NAME_COMBO))
        // Save dialog: a combo box hosted by the details pane of the shell view.
        .or_else(|| {
            edits().find(|&i| {
                let mut up = ancestors(nodes, i);
                up.next().is_some_and(|p| p.class == "ComboBox")
                    && up.next().is_some_and(|p| p.class == "FloatNotifySink")
            })
        })
        .or_else(|| edits().find(|&i| nodes[i].id == FILE_NAME_EDIT))
}

fn kind(nodes: &[Node]) -> Option<Kind> {
    if nodes.first()?.class != "#32770" || !nodes.iter().any(|n| n.class == "SHELLDLL_DefView") {
        return None;
    }
    if breadcrumb(nodes).is_some() {
        Some(Kind::Modern)
    } else {
        file_name_edit(nodes).map(|_| Kind::Legacy)
    }
}

/// Whether `chain` (a window's class, then its ancestors') is the address bar's edit.
fn is_address_edit<'a>(mut chain: impl Iterator<Item = &'a str>) -> bool {
    chain.next() == Some("Edit")
        && chain.any(|c| c == "ComboBoxEx32")
        && chain.any(|c| c == "Address Band Root")
}

fn inspect(hwnd: RawHwnd) -> Option<(Kind, Vec<Node>)> {
    let top = window::hwnd(hwnd);
    // The class test keeps the tree walk away from ordinary windows.
    if Class::of(top).as_str() != "#32770" {
        return None;
    }
    let nodes = window::tree(top);
    Some((kind(&nodes)?, nodes))
}

pub fn is_file_dialog(hwnd: RawHwnd) -> bool {
    inspect(hwnd).is_some()
}

/// Whether `navigate_dialog` can work: old-style dialogs have no address bar.
pub fn can_navigate(hwnd: RawHwnd) -> bool {
    inspect(hwnd).is_some_and(|(kind, _)| kind == Kind::Modern)
}

fn folder_of(nodes: &[Node]) -> Option<String> {
    let crumb = window::hwnd(nodes[breadcrumb(nodes)?].hwnd);
    paths::in_caption(&window::text(crumb)?)
}

/// Whether the dialog shows `folder`, `None` if its address bar does not say. Downloads, Documents and
/// the like have only a name there.
fn shows(nodes: &[Node], folder: &str) -> Option<bool> {
    let caption = window::text(window::hwnd(nodes[breadcrumb(nodes)?].hwnd)).filter(|c| !c.is_empty())?;
    if let Some(shown) = paths::in_caption(&caption) {
        return Some(paths::same(&shown, folder));
    }
    let named = pick::is_named_folder(folder)
        && pick::shown_name(folder).is_some_and(|name| paths::names(&caption, &name));
    named.then_some(true)
}

/// Best effort: `None` when the address bar shows a display name instead of a path.
pub fn current_folder(hwnd: RawHwnd) -> Option<String> {
    folder_of(&inspect(hwnd)?.1)
}

/// Folders of the open Explorer windows, without duplicates, keeping `list()` order (front first).
pub fn dialog_targets(windows: &[ExplorerWindow]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for folder in windows.iter().filter_map(|w| w.folder.as_deref()) {
        if !out.iter().any(|f| paths::same(f, folder)) {
            out.push(folder.to_owned());
        }
    }
    out
}

fn wait_for<T>(limit: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn focus_of(top: HWND) -> Option<HWND> {
    // SAFETY: the process id output is not requested.
    let thread = unsafe { GetWindowThreadProcessId(top, None) };
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: `info` is writable and carries its size.
    unsafe { GetGUIThreadInfo(thread, &mut info) }.ok()?;
    Some(info.hwndFocus)
}

fn focused_address_edit(top: HWND) -> Option<HWND> {
    let focus = focus_of(top)?;
    // SAFETY: plain queries on a handle that may at worst be dead.
    if unsafe { GetAncestor(focus, GA_ROOT) } != top {
        return None;
    }
    let chain: Vec<Class> = std::iter::successors(Some(focus), |&w| {
        // SAFETY: plain query; null ends the chain.
        Some(unsafe { GetAncestor(w, GA_PARENT) }).filter(|p| !p.0.is_null())
    })
    .take(12)
    .map(Class::of)
    .collect();
    is_address_edit(chain.iter().map(Class::as_str)).then_some(focus)
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                dwExtraInfo: crate::input::OWN_INPUT,
                ..Default::default()
            },
        },
    }
}

fn held(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: no pointers involved.
    unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
}

/// Sends Ctrl+L to the dialog, which turns its breadcrumb into an edit.
fn activate_address_bar(top: HWND, start: &Start) -> Result<()> {
    // The user may still hold Ctrl+G or similar; wait so the chord is exactly Ctrl+L.
    let released = wait_for(Duration::from_millis(700), || {
        (![VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter().any(held)).then_some(())
    });
    released.ok_or(ExplorerError::NotStarted)?;
    start.begin()?;
    // SAFETY: plain window calls; UIPI makes them fail for elevated dialogs.
    let front = unsafe {
        let _ = SetForegroundWindow(top);
        wait_for(Duration::from_millis(200), || (GetForegroundWindow() == top).then_some(()))
    };
    front.ok_or(ExplorerError::Timeout)?;
    let l = VIRTUAL_KEY(u16::from(b'L'));
    let chord = [key(VK_CONTROL, false), key(l, false), key(l, true), key(VK_CONTROL, true)];
    // SAFETY: the array and element size match.
    let sent = unsafe { SendInput(&chord, size_of::<INPUT>() as i32) };
    if sent as usize == chord.len() {
        Ok(())
    } else {
        Err(ExplorerError::Unsupported)
    }
}

/// Navigates a modern file dialog through its address bar. The file name field is left as the user
/// had it. Old-style and custom dialogs are `Unsupported`. The service has checked `folder`.
pub fn navigate_dialog(hwnd: RawHwnd, folder: &str, start: &Start) -> Result<()> {
    let (kind, nodes) = inspect(hwnd).ok_or(ExplorerError::Unsupported)?;
    if kind != Kind::Modern {
        return Err(ExplorerError::Unsupported);
    }
    let top = window::hwnd(hwnd);
    // SAFETY: plain query.
    if unsafe { IsHungAppWindow(top) }.as_bool() {
        return Err(ExplorerError::Timeout);
    }
    if shows(&nodes, folder) == Some(true) {
        return Ok(());
    }
    let name_field = file_name_edit(&nodes).map(|i| window::hwnd(nodes[i].hwnd));
    let name = name_field.and_then(window::text);

    activate_address_bar(top, start)?;
    let edit = wait_for(Duration::from_millis(600), || focused_address_edit(top))
        .ok_or(ExplorerError::Unsupported)?;
    let holds_folder = window::set_text(edit, folder)
        && window::text(edit).is_some_and(|t| t == folder)
        && focused_address_edit(top) == Some(edit);
    if !holds_folder {
        window::send_key(edit, VK_ESCAPE.0);
        return Err(ExplorerError::Unsupported);
    }
    if !window::send_key(edit, VK_RETURN.0) {
        return Err(ExplorerError::Timeout);
    }
    // The bar leaves edit mode once it has navigated.
    wait_for(Duration::from_millis(600), || (focused_address_edit(top) != Some(edit)).then_some(()))
        .ok_or(ExplorerError::Timeout)?;

    if let (Some(field), Some(name)) = (name_field, name) {
        if window::text(field).is_some_and(|now| now != name) {
            window::set_text(field, &name);
        }
    }
    Ok(())
}

/// The window of the file list. A dialog makes a new one for every folder.
fn file_list(nodes: &[Node]) -> Option<RawHwnd> {
    nodes.iter().find(|n| n.class == "SHELLDLL_DefView").map(|n| n.hwnd)
}

/// How long the dialog may take to show the folder.
const LOADING: Duration = Duration::from_millis(3000);
/// How long after that the file may take to be listed. Many are not, because of their type.
const LISTING: Duration = Duration::from_millis(700);
/// What the caller needs to get the answer in time.
const MARGIN: Duration = Duration::from_millis(500);

/// Navigates to the file's folder, puts its name into the file name field and marks it in the list. The
/// user presses Open or Save. Once the name is there it is a success: the rest is done as far as the dialog
/// goes along, and ends when the user types.
pub fn pick_file(hwnd: RawHwnd, path: &str, start: &Start, deadline: Instant) -> Result<()> {
    let (parent, leaf) = paths::split(path).ok_or(ExplorerError::NotFound)?;
    // Refuse before moving the dialog if there is nowhere to put the name.
    let (_, nodes) = inspect(hwnd).ok_or(ExplorerError::Unsupported)?;
    let field = file_name_edit(&nodes).ok_or(ExplorerError::Unsupported)?;
    let field = window::hwnd(nodes[field].hwnd);
    let before = file_list(&nodes);
    let there = shows(&nodes, &parent) == Some(true);
    navigate_dialog(hwnd, &parent, start)?;
    start.begin()?;
    if !window::set_text(field, &leaf) || window::text(field).is_none_or(|t| t != leaf) {
        return Err(ExplorerError::Unsupported);
    }
    let limit = (Instant::now() + LOADING).min(deadline - MARGIN);
    let picker = Picker::new(path, &parent, &leaf, limit);
    let mut listed = None;
    let mut refilled = false;
    loop {
        let nodes = window::tree(window::hwnd(hwnd));
        // The dialog makes a new list for a new folder. The old one could have a file of the same name.
        let list = file_list(&nodes).filter(|&l| there || Some(l) != before);
        let arrived = list.filter(|_| shows(&nodes, &parent) != Some(false));
        match window::text(field) {
            Some(text) if text == leaf => {}
            // The dialog empties the field when the selection of the old folder goes. Only once: later it
            // was the user.
            Some(text) if text.is_empty() && !refilled => {
                if arrived.is_some() {
                    refilled = true;
                    window::set_text(field, &leaf);
                }
            }
            // The user types, or the dialog is gone.
            _ => return Ok(()),
        }
        if let Some(list) = arrived {
            let since = *listed.get_or_insert_with(Instant::now);
            if picker.as_ref().is_some_and(|p| p.mark(list)) {
                return Ok(());
            }
            // The field may still be emptied, so this waits also without a picker.
            if since.elapsed() >= LISTING {
                return Ok(());
            }
        }
        if Instant::now() >= limit {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// What is marked in the list and what is in the name field, for tests.
#[cfg(test)]
pub fn state(hwnd: RawHwnd) -> (Option<String>, Option<String>) {
    let nodes = window::tree(window::hwnd(hwnd));
    let field = file_name_edit(&nodes).and_then(|i| window::text(window::hwnd(nodes[i].hwnd)));
    (file_list(&nodes).and_then(pick::marked), field)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(depth, class, id)` in pre-order to the flat form.
    fn tree(rows: &[(usize, &str, i32)]) -> Vec<Node> {
        let mut path: Vec<usize> = Vec::new();
        rows.iter()
            .enumerate()
            .map(|(i, &(depth, class, id))| {
                path.truncate(depth);
                let parent = path.last().copied();
                path.push(i);
                Node { hwnd: i as RawHwnd + 1, class: class.into(), id, parent }
            })
            .collect()
    }

    /// Common item dialog layout as documented by inspection tools; not observed in this task.
    const ADDRESS: [(usize, &str, i32); 6] = [
        (1, "WorkerW", 0),
        (2, "ReBarWindow32", 0),
        (3, "Address Band Root", 0),
        (4, "msctls_progress32", 0),
        (5, "Breadcrumb Parent", 0),
        (6, "ToolbarWindow32", 0),
    ];
    const VIEW: [(usize, &str, i32); 3] =
        [(1, "DUIViewWndClassName", 0), (2, "DirectUIHWND", 0), (3, "SHELLDLL_DefView", 0)];
    const OPEN_NAME: [(usize, &str, i32); 3] =
        [(1, "ComboBoxEx32", 0x47C), (2, "ComboBox", 0x47C), (3, "Edit", 0x47C)];
    const SAVE_NAME: [(usize, &str, i32); 3] =
        [(3, "FloatNotifySink", 0), (4, "ComboBox", 0), (5, "Edit", 0x3E9)];

    fn dialog(parts: &[&[(usize, &str, i32)]]) -> Vec<Node> {
        let mut rows = vec![(0, "#32770", 0)];
        parts.iter().for_each(|p| rows.extend_from_slice(p));
        tree(&rows)
    }

    #[test]
    fn kinds() {
        let open = dialog(&[&ADDRESS, &VIEW, &OPEN_NAME]);
        assert_eq!(kind(&open), Some(Kind::Modern));
        assert_eq!(open[file_name_edit(&open).unwrap()].id, 0x47C);
        let save = dialog(&[&ADDRESS, &VIEW, &SAVE_NAME]);
        assert_eq!(kind(&save), Some(Kind::Modern));
        assert_eq!(save[file_name_edit(&save).unwrap()].id, 0x3E9);
        assert_eq!(kind(&dialog(&[&VIEW, &OPEN_NAME])), Some(Kind::Legacy));
        // A message box, a custom dialog without a shell view, and a bare shell view.
        assert_eq!(kind(&dialog(&[&[(1, "Button", 1), (1, "Static", 2)]])), None);
        assert_eq!(kind(&dialog(&[&OPEN_NAME])), None);
        assert_eq!(kind(&dialog(&[&VIEW])), None);
        assert_eq!(kind(&tree(&[(0, "CabinetWClass", 0)])), None);
        assert_eq!(kind(&[]), None);
    }

    #[test]
    fn address_edit_is_not_the_file_name() {
        let address = [(4, "ComboBoxEx32", 0), (5, "ComboBox", 0), (6, "Edit", 0xA205)];
        let save = dialog(&[&ADDRESS[..4], &address, &VIEW, &SAVE_NAME]);
        assert_eq!(save[file_name_edit(&save).unwrap()].id, 0x3E9);
    }

    #[test]
    fn address_edit_chain() {
        let is = |chain: &[&str]| is_address_edit(chain.iter().copied());
        assert!(is(&[
            "Edit",
            "ComboBox",
            "ComboBoxEx32",
            "msctls_progress32",
            "Address Band Root",
            "ReBarWindow32",
            "#32770"
        ]));
        assert!(!is(&["Edit", "ComboBox", "ComboBoxEx32", "#32770"]));
        assert!(!is(&["Edit", "ComboBox", "FloatNotifySink", "#32770"]));
        assert!(!is(&["DirectUIHWND", "ComboBoxEx32", "Address Band Root"]));
    }

    #[test]
    fn targets_are_deduplicated_in_order() {
        let window = |folder: Option<&str>| ExplorerWindow {
            hwnd: 1,
            tab: 2,
            folder: folder.map(str::to_owned),
            title: String::new(),
        };
        let list = [window(Some(r"C:\b")), window(None), window(Some(r"C:\a")), window(Some(r"c:\B\"))];
        assert_eq!(dialog_targets(&list), [r"C:\b", r"C:\a"]);
    }
}
