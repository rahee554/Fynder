//! Decides whether a key press belongs to a file list. Called from the keyboard hook.
use super::window::{self, Class};
use crate::events::{TypeHost, TypeTarget};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Menu or move/size loop.
const BUSY_FLAGS: u32 = GUI_INMENUMODE.0 | GUI_INMOVESIZE.0 | GUI_POPUPMENUMODE.0 | GUI_SYSTEMMENUMODE.0;

/// The facts the decision needs.
#[derive(Clone, Copy, Debug)]
pub struct Focused<'a> {
    pub top_class: &'a str,
    pub focus_class: &'a str,
    pub parent_class: &'a str,
    /// `GUITHREADINFO.flags`.
    pub flags: u32,
    pub composing: bool,
}

fn host_of_top(class: &str) -> Option<TypeHost> {
    match class {
        "CabinetWClass" | "ExploreWClass" => Some(TypeHost::Explorer),
        "Progman" | "WorkerW" => Some(TypeHost::Desktop),
        // A file dialog is a `#32770` with a shell view; the parent check below proves the view.
        "#32770" => Some(TypeHost::FileDialog),
        _ => None,
    }
}

pub fn decide(f: &Focused) -> Option<TypeHost> {
    let list =
        matches!(f.focus_class, "DirectUIHWND" | "SysListView32") && f.parent_class == "SHELLDLL_DefView";
    if !list || f.flags & BUSY_FLAGS != 0 || f.composing {
        return None;
    }
    host_of_top(f.top_class)
}

/// Legacy IMM composition windows of the thread. TSF IMEs draw in another process and cannot be seen
/// without messages.
fn composing(thread: u32) -> bool {
    unsafe extern "system" fn find(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: plain query.
        let visible = unsafe { IsWindowVisible(window) }.as_bool();
        if visible && Class::of(window).as_str() == "MSCTFIME Composition" {
            // SAFETY: `found` is the bool passed below, alive for the whole enumeration.
            unsafe { *(found.0 as *mut bool) = true };
            return false.into();
        }
        true.into()
    }
    let mut found = false;
    // SAFETY: the callback only uses `found` during this call.
    let _ = unsafe { EnumThreadWindows(thread, Some(find), LPARAM(&mut found as *mut _ as isize)) };
    found
}

/// Classifies `focus` inside the top-level window `top`. Queries only.
fn inspect(top: HWND, focus: HWND, flags: u32, thread: u32) -> Option<TypeTarget> {
    let top_class = Class::of(top);
    host_of_top(top_class.as_str())?;
    // SAFETY: plain queries; a dead handle yields null or an error.
    let (root, parent) = unsafe { (GetAncestor(focus, GA_ROOT), GetParent(focus).ok()?) };
    if root != top {
        return None;
    }
    let (focus_class, parent_class) = (Class::of(focus), Class::of(parent));
    let mut facts = Focused {
        top_class: top_class.as_str(),
        focus_class: focus_class.as_str(),
        parent_class: parent_class.as_str(),
        flags,
        composing: false,
    };
    decide(&facts)?;
    facts.composing = composing(thread);
    Some(TypeTarget { host: decide(&facts)?, top: window::raw(top), list: window::raw(focus) })
}

/// The file list that has keyboard focus right now, or `None` for anything else: address bar, search
/// box, rename edit, navigation tree, any other program, or an IME composition in progress.
///
/// Runs inside a low-level hook: plain window queries only (`GetForegroundWindow`,
/// `GetGUIThreadInfo`, class names); no COM, no UI Automation, no cross-process messages, well under
/// 1 ms.
pub fn classify_foreground() -> Option<TypeTarget> {
    // SAFETY: no arguments.
    let top = unsafe { GetForegroundWindow() };
    if top.is_invalid() {
        return None;
    }
    // SAFETY: the process id output is not requested.
    let thread = unsafe { GetWindowThreadProcessId(top, None) };
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: `info` is writable and carries its size.
    unsafe { GetGUIThreadInfo(thread, &mut info) }.ok()?;
    inspect(top, info.hwndFocus, info.flags.0, thread)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn host(top: &str, focus: &str, parent: &str) -> Option<TypeHost> {
        decide(&Focused {
            top_class: top,
            focus_class: focus,
            parent_class: parent,
            flags: 0,
            composing: false,
        })
    }

    #[test]
    fn file_lists() {
        use TypeHost::*;
        let view = "SHELLDLL_DefView";
        assert_eq!(host("CabinetWClass", "DirectUIHWND", view), Some(Explorer));
        assert_eq!(host("ExploreWClass", "SysListView32", view), Some(Explorer));
        assert_eq!(host("Progman", "SysListView32", view), Some(Desktop));
        assert_eq!(host("WorkerW", "SysListView32", view), Some(Desktop));
        assert_eq!(host("#32770", "DirectUIHWND", view), Some(FileDialog));
    }

    #[test]
    fn everything_else() {
        // Parent chains as seen in Explorer on build 26300, plus rename edits and other programs.
        for (top, focus, parent) in [
            ("CabinetWClass", "SysTreeView32", "NamespaceTreeControl"),
            ("CabinetWClass", "DirectUIHWND", "DUIViewWndClassName"),
            ("CabinetWClass", "DirectUIHWND", "DirectUIHWND"),
            ("CabinetWClass", "InputSiteWindowClass", "Microsoft.UI.Content.DesktopChildSiteBridge"),
            ("CabinetWClass", "Edit", "CtrlNotifySink"),
            ("Progman", "Edit", "SysListView32"),
            ("#32770", "Edit", "ComboBox"),
            ("#32770", "SysListView32", "#32770"),
            ("Chrome_WidgetWin_1", "DirectUIHWND", "SHELLDLL_DefView"),
        ] {
            assert_eq!(host(top, focus, parent), None, "{top} {focus} {parent}");
        }
    }

    #[test]
    fn menus_moving_and_composition() {
        let list = Focused {
            top_class: "CabinetWClass",
            focus_class: "DirectUIHWND",
            parent_class: "SHELLDLL_DefView",
            flags: 0,
            composing: false,
        };
        for flags in [GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE] {
            assert_eq!(decide(&Focused { flags: flags.0, ..list }), None);
        }
        assert_eq!(decide(&Focused { composing: true, ..list }), None);
        assert!(decide(&Focused { flags: GUI_CARETBLINKING.0, ..list }).is_some());
    }

    /// Read-only: times the real queries against whatever lists exist on this desktop.
    #[test]
    fn measure() {
        let time = |name: &str, run: &dyn Fn() -> Option<TypeTarget>| {
            const RUNS: u32 = 1000;
            let start = Instant::now();
            let mut last = None;
            for _ in 0..RUNS {
                last = run();
            }
            let each = start.elapsed().as_secs_f64() * 1e6 / f64::from(RUNS);
            println!("{name}: {each:.2} us, {:?}", last.map(|t| t.host));
        };
        time("classify_foreground", &classify_foreground);
        for top in window::top_level() {
            if host_of_top(Class::of(top).as_str()).is_none() {
                continue;
            }
            let nodes = window::tree(top);
            let Some(list) = nodes.iter().find(|n| {
                matches!(n.class.as_str(), "DirectUIHWND" | "SysListView32")
                    && n.parent.is_some_and(|p| nodes[p].class == "SHELLDLL_DefView")
            }) else {
                continue;
            };
            // SAFETY: the process id output is not requested.
            let thread = unsafe { GetWindowThreadProcessId(top, None) };
            time(Class::of(top).as_str(), &|| {
                let mut info =
                    GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
                // SAFETY: `info` is writable and carries its size.
                let _ = unsafe { GetGUIThreadInfo(thread, &mut info) };
                inspect(top, window::hwnd(list.hwnd), 0, thread)
            });
        }
    }
}
