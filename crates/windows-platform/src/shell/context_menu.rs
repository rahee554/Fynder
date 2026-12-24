//! The Explorer context menu for items of one folder, shown at a screen point from a hidden window
//! on its own thread.
use std::cell::RefCell;
use std::path::{Path, PathBuf};

use windows::core::{Interface, PCSTR, PCWSTR, PSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IContextMenu, IContextMenu2, IContextMenu3, IShellFolder, SHBindToParent, CMF_CANRENAME,
    CMF_EXTENDEDVERBS, CMF_NORMAL, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, GCS_VERBW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    PeekMessageW, PostMessageW, SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenuEx, TranslateMessage,
    GWLP_WNDPROC, HMENU, MSG, PM_REMOVE, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DRAWITEM,
    WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::actions::ActionError;
use super::{hwnd, wide, ComGuard, Pidl};

#[derive(Debug, PartialEq, Eq)]
pub enum MenuOutcome {
    Dismissed,
    Invoked,
    /// "Rename" needs an edit box: the app shows its own and runs `Action::Rename`.
    Rename,
}

const FIRST_ID: u32 = 1;
const LAST_ID: u32 = 0x7FFF;
const CMIC_MASK_NOASYNC: u32 = 0x100;
const CMIC_MASK_UNICODE: u32 = 0x4000;
const CMIC_MASK_PTINVOKE: u32 = 0x2000_0000;

thread_local! {
    /// The menu that owner-draw and submenu messages are forwarded to.
    static ACTIVE: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if matches!(message, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        let menu = ACTIVE.with(|m| m.borrow().clone());
        if let Some(menu) = menu {
            if let Ok(m3) = menu.cast::<IContextMenu3>() {
                let mut result = LRESULT(0);
                // SAFETY: forwarding the parameters Windows just gave us.
                if unsafe { m3.HandleMenuMsg2(message, wparam, lparam, Some(&mut result)) }.is_ok() {
                    return result;
                }
            } else if let Ok(m2) = menu.cast::<IContextMenu2>() {
                // SAFETY: as above.
                if unsafe { m2.HandleMenuMsg(message, wparam, lparam) }.is_ok() {
                    return LRESULT(isize::from(message != WM_INITMENUPOPUP));
                }
            }
        }
    }
    // SAFETY: default processing with the original parameters.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

struct Window(HWND);

impl Window {
    /// A hidden window: a system class with our procedure, so no class registration is needed.
    fn new() -> windows::core::Result<Window> {
        let class = wide("STATIC");
        // SAFETY: created, subclassed and destroyed on this thread; window_proc has the right ABI.
        unsafe {
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(class.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )?;
            SetWindowLongPtrW(window, GWLP_WNDPROC, window_proc as *const () as isize);
            Ok(Window(window))
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: our window on this thread.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: our menu, destroyed once.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

/// The shell's menu object for items that share a parent folder.
fn menu_for(paths: &[PathBuf], owner: HWND) -> Result<IContextMenu, ActionError> {
    let first = paths.first().ok_or(ActionError::NoTargets)?;
    if paths.iter().any(|p| p.parent() != first.parent()) {
        return Err(ActionError::Refused("the items are in different folders".into()));
    }
    let pidls = paths
        .iter()
        .map(|p| Pidl::parse(p).map_err(|_| ActionError::NotFound(p.clone())))
        .collect::<Result<Vec<_>, _>>()?;
    let mut folder: Option<IShellFolder> = None;
    let mut children: Vec<*const ITEMIDLIST> = Vec::with_capacity(pidls.len());
    for pidl in &pidls {
        let mut child = std::ptr::null_mut();
        // SAFETY: child points into `pidl`, which outlives every use below.
        let parent: IShellFolder = unsafe { SHBindToParent(pidl.0, Some(&mut child))? };
        folder.get_or_insert(parent);
        children.push(child.cast_const());
    }
    let folder = folder.ok_or(ActionError::NoTargets)?;
    // SAFETY: the children belong to this folder and are alive.
    Ok(unsafe { folder.GetUIObjectOf(owner, &children, None)? })
}

fn populate(menu: &IContextMenu, popup: &Menu, extended: bool) -> windows::core::Result<()> {
    let mut flags = CMF_NORMAL | CMF_CANRENAME;
    if extended {
        flags |= CMF_EXTENDEDVERBS;
    }
    // SAFETY: popup is a live empty menu.
    unsafe { menu.QueryContextMenu(popup.0, 0, FIRST_ID, LAST_ID, flags).ok() }
}

fn verb_of(menu: &IContextMenu, offset: u32) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: with GCS_VERBW the buffer is filled with up to len wide characters.
    let got = unsafe {
        menu.GetCommandString(
            offset as usize,
            GCS_VERBW,
            None,
            PSTR(buf.as_mut_ptr().cast()),
            buf.len() as u32,
        )
    };
    match got {
        Ok(()) => super::from_wide(&buf).to_string_lossy().to_lowercase(),
        Err(_) => String::new(),
    }
}

fn pump_messages() {
    let mut message = MSG::default();
    // SAFETY: standard message loop on this thread's queue.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn show_on_this_thread(
    paths: &[PathBuf],
    (x, y): (i32, i32),
    owner: isize,
    extended: bool,
) -> Result<MenuOutcome, ActionError> {
    let _com = ComGuard::new();
    let window = Window::new()?;
    let menu = menu_for(paths, window.0)?;
    let popup = Menu(
        // SAFETY: plain creation, owned by the guard.
        unsafe { CreatePopupMenu()? },
    );
    populate(&menu, &popup, extended)?;
    ACTIVE.with(|m| *m.borrow_mut() = Some(menu.clone()));
    // SAFETY: menu and window are alive. Without the foreground the menu would not close on a
    // click elsewhere; the WM_NULL is the documented companion.
    let chosen = unsafe {
        let _ = SetForegroundWindow(window.0);
        let chosen = TrackPopupMenuEx(popup.0, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, x, y, window.0, None).0;
        let _ = PostMessageW(Some(window.0), WM_NULL, WPARAM(0), LPARAM(0));
        chosen as u32
    };
    ACTIVE.with(|m| m.borrow_mut().take());
    if chosen < FIRST_ID {
        return Ok(MenuOutcome::Dismissed);
    }
    let offset = chosen - FIRST_ID;
    if verb_of(&menu, offset) == "rename" {
        return Ok(MenuOutcome::Rename);
    }
    let dir = paths[0].parent().map(Path::to_path_buf).unwrap_or_default();
    let dir_w = wide(dir);
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE | CMIC_MASK_NOASYNC,
        hwnd: hwnd(owner).unwrap_or(window.0),
        // MAKEINTRESOURCE: the menu offset instead of a verb string.
        lpVerb: PCSTR(offset as usize as *const u8),
        lpVerbW: PCWSTR(offset as usize as *const u16),
        lpDirectoryW: PCWSTR(dir_w.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: POINT { x, y },
        ..Default::default()
    };
    // SAFETY: cbSize tells the handler this is the extended structure; dir_w outlives the call.
    let invoked = unsafe { menu.InvokeCommand((&raw const info).cast::<CMINVOKECOMMANDINFO>()) };
    pump_messages();
    match invoked.map_err(ActionError::from) {
        Ok(()) => Ok(MenuOutcome::Invoked),
        Err(ActionError::Cancelled) => Ok(MenuOutcome::Dismissed),
        Err(e) => Err(e),
    }
}

/// Blocks until the menu is closed. `extended` = Shift was held.
pub fn show(
    paths: &[PathBuf],
    point: (i32, i32),
    owner_hwnd: isize,
    extended: bool,
) -> Result<MenuOutcome, ActionError> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("context-menu".into())
            .spawn_scoped(scope, || show_on_this_thread(paths, point, owner_hwnd, extended))?
            .join()
            .unwrap_or_else(|_| Err(ActionError::Refused("the context menu failed".into())))
    })
}

#[cfg(test)]
mod tests {
    use super::super::testutil::TempDir;
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount;

    /// Builds the menu without any window on screen.
    #[test]
    fn builds_a_menu_for_temp_files() {
        let _com = ComGuard::new();
        let dir = TempDir::new("menu");
        let files: Vec<PathBuf> = ["a.txt", "b.txt"].iter().map(|n| dir.path().join(n)).collect();
        for f in &files {
            std::fs::write(f, "x").expect("write");
        }
        let start = std::time::Instant::now();
        let menu = menu_for(&files, HWND::default()).expect("menu object");
        // SAFETY: a menu that is never shown.
        let popup = Menu(unsafe { CreatePopupMenu() }.expect("popup"));
        populate(&menu, &popup, false).expect("query");
        // SAFETY: live menu.
        let count = unsafe { GetMenuItemCount(Some(popup.0)) };
        println!("{count} menu items in {:?}", start.elapsed());
        assert!(count > 3);
        let mixed = [files[0].clone(), std::env::temp_dir()];
        assert!(matches!(menu_for(&mixed, HWND::default()), Err(ActionError::Refused(_))));
    }

    /// Expect the Explorer menu at the top left, with working submenus ("Send to"); press Escape.
    #[test]
    #[ignore = "shows a menu and takes the foreground"]
    fn show_menu() {
        let dir = TempDir::new("menu-ui");
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "x").expect("write");
        println!("{:?}", show(&[file], (100, 100), 0, false));
    }
}
