//! Explorer windows and tabs through shell COM. Runs on the `ExplorerService` worker, never in the
//! hook.
use super::service::{ExplorerError, Result, Start};
use super::{paths, window};
use crate::events::RawHwnd;
use std::time::{Duration, Instant};
use windows::core::{Interface, HSTRING, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IServiceProvider, CLSCTX_ALL};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{
    IsHungAppWindow, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindowAsync, SW_RESTORE,
};

const TAB_CLASS: &str = "ShellTabWindowClass";
const POLL: Duration = Duration::from_millis(25);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplorerWindow {
    pub hwnd: RawHwnd,
    /// The tab's window inside the frame.
    pub tab: RawHwnd,
    /// `None` for This PC and other virtual folders.
    pub folder: Option<String>,
    pub title: String,
}

/// Which call moved the tab; reported so the live test can show what works cross-process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigateMethod {
    /// Already showing the folder.
    None,
    BrowseObject,
    Navigate2,
}

/// An absolute PIDL, freed on drop.
struct Pidl(*mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        // SAFETY: the pointer came from the shell allocator and is freed once.
        unsafe { ILFree(Some(self.0)) }
    }
}

impl Pidl {
    fn parse(path: &str) -> Result<Self> {
        let mut pidl = std::ptr::null_mut();
        // SAFETY: the name is NUL-terminated and `pidl` receives an owned list on success.
        unsafe { SHParseDisplayName(&HSTRING::from(path), None, &mut pidl, 0, None) }
            .map_err(|_| ExplorerError::NotFound)?;
        Ok(Self(pidl))
    }

    fn filesystem_path(&self) -> Option<String> {
        // SAFETY: valid PIDL; the returned string is freed below.
        let name: PWSTR = unsafe { SHGetNameFromIDList(self.0, SIGDN_FILESYSPATH) }.ok()?;
        // SAFETY: NUL-terminated string from the shell.
        let path = unsafe { name.to_string() }.ok();
        // SAFETY: allocated by SHGetNameFromIDList with the COM allocator.
        unsafe { CoTaskMemFree(Some(name.0 as *const _)) };
        path
    }
}

struct Tab {
    web: IWebBrowser2,
    browser: IShellBrowser,
    frame: RawHwnd,
    tab: RawHwnd,
}

impl Tab {
    fn folder(&self) -> Option<String> {
        // SAFETY: COM calls on live proxies; the PIDL is owned by `Pidl`.
        unsafe {
            let view = self.browser.QueryActiveShellView().ok()?;
            let folder: IPersistFolder2 = view.cast::<IFolderView>().ok()?.GetFolder().ok()?;
            Pidl(folder.GetCurFolder().ok()?).filesystem_path()
        }
    }

    fn is_on(&self, folder: &str) -> bool {
        self.folder().is_some_and(|f| paths::same(&f, folder))
    }

    /// Brings the frame forward and lets Explorer focus its own file list.
    fn focus(&self) {
        let frame = window::hwnd(self.frame);
        // SAFETY: window calls on a handle that may at worst be dead; COM call on a live proxy.
        unsafe {
            if IsIconic(frame).as_bool() {
                let _ = ShowWindowAsync(frame, SW_RESTORE);
            }
            let _ = SetForegroundWindow(frame);
            if let Ok(view) = self.browser.QueryActiveShellView() {
                let _ = view.UIActivate(SVUIA_ACTIVATE_FOCUS.0 as u32);
            }
        }
    }
}

fn tab_of(web: IWebBrowser2) -> Option<Tab> {
    // SAFETY: COM calls on a live proxy.
    unsafe {
        let frame = web.HWND().ok()?.0 as RawHwnd;
        if IsHungAppWindow(window::hwnd(frame)).as_bool() {
            return None;
        }
        let services: IServiceProvider = web.cast().ok()?;
        let browser: IShellBrowser = services.QueryService(&SID_STopLevelBrowser).ok()?;
        let tab = window::raw(browser.GetWindow().ok()?);
        Some(Tab { web, browser, frame, tab })
    }
}

fn tabs() -> Result<Vec<Tab>> {
    // SAFETY: COM is initialised on this thread; entries that fail are skipped.
    unsafe {
        let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        Ok((0..all.Count()?)
            .filter_map(|i| all.Item(&VARIANT::from(i)).ok()?.cast().ok())
            .filter_map(tab_of)
            .collect())
    }
}

/// The visible tab of a frame: the first visible tab window in z-order.
fn visible_tab(frame: HWND) -> Option<RawHwnd> {
    let mut current = window::child(frame);
    let mut first = None;
    while let Some(w) = current {
        if window::Class::of(w).as_str() == TAB_CLASS {
            // SAFETY: plain query.
            if unsafe { IsWindowVisible(w) }.as_bool() {
                return Some(window::raw(w));
            }
            first = first.or(Some(window::raw(w)));
        }
        current = window::next(w);
    }
    first
}

/// Index of the visible tab among `(frame, tab)` pairs. A frame with a single entry needs no tab
/// match; with several and none matching, nothing is guessed.
fn pick_active(tabs: &[(RawHwnd, RawHwnd)], frame: RawHwnd, visible: Option<RawHwnd>) -> Option<usize> {
    let of_frame = || (0..tabs.len()).filter(|&i| tabs[i].0 == frame);
    of_frame()
        .find(|&i| Some(tabs[i].1) == visible)
        .or_else(|| of_frame().next().filter(|_| of_frame().count() == 1))
}

fn active_tab(frame: RawHwnd) -> Result<Tab> {
    let mut tabs = tabs()?;
    let keys: Vec<_> = tabs.iter().map(|t| (t.frame, t.tab)).collect();
    let index = pick_active(&keys, frame, visible_tab(window::hwnd(frame))).ok_or(ExplorerError::NotFound)?;
    Ok(tabs.swap_remove(index))
}

pub(super) fn active_folder(hwnd: RawHwnd) -> Result<Option<String>> {
    Ok(active_tab(hwnd)?.folder())
}

pub(super) fn list() -> Result<Vec<ExplorerWindow>> {
    let tabs = tabs()?;
    let keys: Vec<_> = tabs.iter().map(|t| (t.frame, t.tab)).collect();
    let mut out = Vec::with_capacity(tabs.len());
    for top in window::top_level() {
        let frame = window::raw(top);
        let active = pick_active(&keys, frame, visible_tab(top));
        let rest = (0..tabs.len()).filter(|&i| Some(i) != active && keys[i].0 == frame);
        for i in active.into_iter().chain(rest) {
            let tab = &tabs[i];
            // SAFETY: COM call on a live proxy.
            let title = unsafe { tab.web.LocationName() };
            out.push(ExplorerWindow {
                hwnd: frame,
                tab: tab.tab,
                folder: tab.folder(),
                title: title.map(|t| String::from_utf16_lossy(&t)).unwrap_or_default(),
            });
        }
    }
    Ok(out)
}

/// An existing directory given as an absolute path, in normal form. Anything else must not reach
/// the shell, which would open a file or URL.
pub(super) fn directory(path: &str) -> Result<String> {
    let path = paths::normalize(path);
    if paths::is_absolute(&path) && std::path::Path::new(&path).is_dir() {
        Ok(path)
    } else {
        Err(ExplorerError::NotFound)
    }
}

fn wait_until(deadline: Instant, mut done: impl FnMut() -> bool) -> bool {
    while !done() {
        if Instant::now() + POLL >= deadline {
            return false;
        }
        std::thread::sleep(POLL);
    }
    true
}

fn go(tab: &Tab, folder: &str, start: &Start, deadline: Instant) -> Result<NavigateMethod> {
    if tab.is_on(folder) {
        return Ok(NavigateMethod::None);
    }
    let pidl = Pidl::parse(folder)?;
    let target = pidl.filesystem_path().ok_or(ExplorerError::NotFound)?;
    start.begin()?;
    // SAFETY: valid absolute PIDL, marshalled by the shell's proxy.
    let browsed = unsafe { tab.browser.BrowseObject(pidl.0, SBSP_SAMEBROWSER | SBSP_ABSOLUTE) };
    let method = if browsed.is_ok() {
        NavigateMethod::BrowseObject
    } else {
        // SAFETY: the VARIANT owns its string and outlives the call.
        unsafe { tab.web.Navigate2(&VARIANT::from(target.as_str()), None, None, None, None)? };
        NavigateMethod::Navigate2
    };
    // Navigation is asynchronous.
    if wait_until(deadline, || tab.is_on(&target)) {
        Ok(method)
    } else {
        Err(ExplorerError::Timeout)
    }
}

/// `folder` comes from [`directory`].
pub(super) fn navigate(
    hwnd: RawHwnd,
    folder: &str,
    start: &Start,
    deadline: Instant,
) -> Result<NavigateMethod> {
    let tab = active_tab(hwnd)?;
    let method = go(&tab, folder, start, deadline)?;
    start.begin()?;
    tab.focus();
    Ok(method)
}

fn selection(tab: &Tab) -> Result<Vec<String>> {
    // SAFETY: automation calls on live proxies.
    unsafe {
        let view: IShellFolderViewDual = tab.web.Document()?.cast()?;
        let items = view.SelectedItems()?;
        Ok((0..items.Count()?)
            .filter_map(|i| items.Item(&VARIANT::from(i)).ok()?.Path().ok())
            .map(|p| String::from_utf16_lossy(&p))
            .collect())
    }
}

pub(super) fn selected_items(hwnd: RawHwnd) -> Result<Vec<String>> {
    selection(&active_tab(hwnd)?)
}

fn select_in(tab: &Tab, path: &str, start: &Start, deadline: Instant) -> Result<()> {
    let pidl = Pidl::parse(path)?;
    let flags = (SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_ENSUREVISIBLE.0 | SVSI_FOCUSED.0) as u32;
    start.begin()?;
    tab.focus();
    // A freshly navigated view fills asynchronously, so repeat until the selection shows it.
    let selected = wait_until(deadline, || {
        // SAFETY: the last ID points into `pidl`, which outlives the call.
        unsafe {
            if let Ok(view) = tab.browser.QueryActiveShellView() {
                let _ = view.SelectItem(ILFindLastID(pidl.0), flags);
            }
        }
        selection(tab).is_ok_and(|s| s.iter().any(|p| paths::same(p, path)))
    });
    if selected {
        Ok(())
    } else {
        Err(ExplorerError::Timeout)
    }
}

/// An existing item with a parent folder, as `(parent, path)`.
pub(super) fn item(path: &str) -> Result<(String, String)> {
    let path = paths::normalize(path);
    let parent = paths::split(&path).ok_or(ExplorerError::NotFound)?.0;
    if paths::is_absolute(&path) && std::fs::symlink_metadata(&path).is_ok() {
        Ok((parent, path))
    } else {
        Err(ExplorerError::NotFound)
    }
}

/// `parent` and `path` come from [`item`].
pub(super) fn select(
    hwnd: RawHwnd,
    parent: &str,
    path: &str,
    start: &Start,
    deadline: Instant,
) -> Result<()> {
    let tab = active_tab(hwnd)?;
    go(&tab, parent, start, deadline)?;
    select_in(&tab, path, start, deadline)
}

/// The visible tab that shows `folder`, front window first.
fn showing(folder: &str) -> Option<Tab> {
    let open = list().ok()?.into_iter().find(|w| {
        visible_tab(window::hwnd(w.hwnd)) == Some(w.tab)
            && w.folder.as_deref().is_some_and(|f| paths::same(f, folder))
    })?;
    active_tab(open.hwnd).ok()
}

/// `parent` and `path` come from [`item`].
pub(super) fn reveal(parent: &str, path: &str, start: &Start, deadline: Instant) -> Result<()> {
    if let Some(tab) = showing(parent) {
        return select_in(&tab, path, start, deadline);
    }
    let pidl = Pidl::parse(path)?;
    start.begin()?;
    // SAFETY: with no child list the call selects the item `pidl` names in its parent.
    unsafe { SHOpenFolderAndSelectItems(pidl.0, None, 0)? };
    // The new window does not always select the item, seen on Windows Server 2025.
    let mut tab = None;
    wait_until(deadline, || {
        tab = showing(parent);
        tab.is_some()
    });
    tab.map_or(Ok(()), |tab| select_in(&tab, path, start, deadline))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_matching() {
        let tabs = [(1, 10), (1, 11), (2, 20), (3, 30)];
        assert_eq!(pick_active(&tabs, 1, Some(11)), Some(1));
        assert_eq!(pick_active(&tabs, 1, Some(10)), Some(0));
        assert_eq!(pick_active(&tabs, 1, Some(99)), None);
        assert_eq!(pick_active(&tabs, 1, None), None);
        assert_eq!(pick_active(&tabs, 2, Some(99)), Some(2));
        assert_eq!(pick_active(&tabs, 3, None), Some(3));
        assert_eq!(pick_active(&tabs, 4, Some(10)), None);
    }

    #[test]
    fn only_existing_directories_are_navigable() {
        let temp = std::env::temp_dir();
        assert!(directory(&temp.to_string_lossy()).is_ok());
        for bad in ["shell:startup", "http://example.com", "..", r"C:\Windows\notepad.exe"] {
            assert_eq!(directory(bad), Err(ExplorerError::NotFound), "{bad}");
        }
    }
}
