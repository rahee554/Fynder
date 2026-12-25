//! Notification area icon and its menu.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, FindWindowW, InsertMenuW, LoadImageW,
    PostMessageW, SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenuEx, HICON, IMAGE_ICON,
    LR_DEFAULTCOLOR, MF_BYPOSITION, MF_SEPARATOR, MF_STRING, SM_CXSMICON, TPM_BOTTOMALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

use crate::events::TrayCommand;

pub(super) const ICON_ID: u32 = 1;
/// The brand icon that `crates/app/build.rs` puts into the program.
const ICON_RESOURCE: usize = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrayStatus {
    #[default]
    Idle,
    Busy,
    Paused,
}

/// Menu id of the update entry, apart from the fixed entries so that "Open" stays the default.
const UPDATE_ID: usize = 100;

/// What the taskbar sends when the icon is clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Messages {
    /// Only mouse messages, without a position.
    Plain,
    /// The taskbar accepted `NOTIFYICON_VERSION_4`. Replacements for it do so and may still send
    /// plain messages only.
    Promised,
    /// A message of `NOTIFYICON_VERSION_4` did arrive.
    Version4,
}

pub(super) struct Tray {
    window: isize,
    callback: u32,
    icon: HICON,
    tooltip: String,
    pub status: TrayStatus,
    pub visible: bool,
    pub messages: Messages,
    /// The menu entry that installs a ready update.
    pub update: Option<String>,
    /// The last message was the one about that update, so a click on it installs.
    pub update_told: bool,
}

impl Tray {
    pub fn new(window: HWND, callback: u32) -> Self {
        Self {
            window: window.0 as isize,
            callback,
            icon: HICON::default(),
            tooltip: "Fynder".into(),
            status: TrayStatus::Idle,
            visible: false,
            messages: Messages::Plain,
            update: None,
            update_told: false,
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(self.window as *mut _),
            uID: ICON_ID,
            ..Default::default()
        }
    }

    fn filled(&self) -> NOTIFYICONDATAW {
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = self.callback;
        data.hIcon = self.icon;
        copy(&mut data.szTip, &self.tooltip);
        data
    }

    /// Adds the icon again (start, Explorer restart) or removes it.
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        if !visible {
            // SAFETY: the structure is complete for NIM_DELETE.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
            return;
        }
        self.redraw_icon();
        let mut data = self.filled();
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: `data` is fully initialised; the icon and strings live in it or in `self`.
        unsafe {
            // A busy shell may add the icon and still report a timeout.
            if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
            }
            let accepted = Shell_NotifyIconW(NIM_SETVERSION, &data).as_bool();
            self.messages = if accepted { Messages::Promised } else { Messages::Plain };
        }
    }

    pub fn set_status(&mut self, tooltip: String, status: TrayStatus) {
        self.tooltip = tooltip;
        self.status = status;
        self.update();
    }

    /// Theme or DPI changed, or the status text did.
    pub fn update(&mut self) {
        if !self.visible {
            return;
        }
        self.redraw_icon();
        // SAFETY: as in `set_visible`.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.filled()) };
    }

    /// `update`: a click on the message installs the update.
    pub fn notify(&mut self, title: &str, text: &str, update: bool) {
        if !self.visible {
            return;
        }
        self.update_told = update;
        let mut data = self.data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_INFO;
        copy(&mut data.szInfoTitle, title);
        copy(&mut data.szInfo, text);
        // SAFETY: as in `set_visible`.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    fn redraw_icon(&mut self) {
        // SAFETY: plain queries.
        let size = unsafe {
            let dpi = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())
                .map(|taskbar| GetDpiForWindow(taskbar))
                .ok()
                .filter(|&dpi| dpi != 0)
                .unwrap_or_else(|| GetDpiForSystem());
            GetSystemMetricsForDpi(SM_CXSMICON, dpi)
        };
        // SAFETY: reads a resource of this program; the icon is ours to destroy.
        let icon = unsafe {
            GetModuleHandleW(None).and_then(|module| {
                let name = PCWSTR(ICON_RESOURCE as *const u16);
                LoadImageW(Some(module.into()), name, IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
            })
        };
        if let Ok(icon) = icon {
            let old = std::mem::replace(&mut self.icon, HICON(icon.0));
            if !old.is_invalid() {
                // SAFETY: created by us; the shell keeps its own copy.
                let _ = unsafe { DestroyIcon(old) };
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if self.visible {
            self.set_visible(false);
        }
        if !self.icon.is_invalid() {
            // SAFETY: created by us, destroyed once.
            let _ = unsafe { DestroyIcon(self.icon) };
        }
    }
}

fn copy(target: &mut [u16], text: &str) {
    let room = target.len().saturating_sub(1);
    let mut len = 0;
    for c in text.chars() {
        let mut units = [0; 2];
        let units = c.encode_utf16(&mut units);
        if len + units.len() > room {
            break;
        }
        target[len..len + units.len()].copy_from_slice(units);
        len += units.len();
    }
    target[len..].fill(0);
}

/// Shows the menu at the given screen point and returns the chosen command. Pumps messages while
/// open, so the caller must hold no borrows.
pub(super) fn show_menu(
    window: HWND,
    x: i32,
    y: i32,
    status: TrayStatus,
    update: Option<&str>,
) -> Option<TrayCommand> {
    let pause = if status == TrayStatus::Paused {
        (w!("&Resume indexing"), TrayCommand::ResumeIndexing)
    } else {
        (w!("&Pause indexing"), TrayCommand::PauseIndexing)
    };
    let items = [
        Some((w!("&Open"), TrayCommand::Open)),
        Some((w!("&Deep search"), TrayCommand::DeepSearch)),
        None,
        Some(pause),
        Some((w!("Search &widget"), TrayCommand::ToggleWidget)),
        Some((w!("&Settings"), TrayCommand::Settings)),
        None,
        Some((w!("E&xit"), TrayCommand::Exit)),
    ];
    // SAFETY: the menu is destroyed below on every path.
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    for (index, item) in items.iter().enumerate() {
        // SAFETY: the labels are static strings. Ids start at 1 because 0 means "cancelled".
        let _ = unsafe {
            match item {
                Some((label, _)) => AppendMenuW(menu, MF_STRING, index + 1, *label),
                None => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
            }
        };
    }
    if let Some(label) = update {
        let label = super::wide(label);
        // SAFETY: the menu copies the label during the call.
        unsafe {
            let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_STRING, UPDATE_ID, PCWSTR(label.as_ptr()));
            let _ = InsertMenuW(menu, 1, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null());
        }
    }
    // SAFETY: the window is ours and the menu valid. Foreground before and WM_NULL after are
    // needed for the menu to close on an outside click.
    let chosen = unsafe {
        let _ = SetMenuDefaultItem(menu, 1, 0);
        let _ = SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
        let chosen = TrackPopupMenuEx(menu, flags.0, x, y, window, None);
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        chosen.0
    };
    let index = usize::try_from(chosen).ok()?.checked_sub(1)?;
    if index + 1 == UPDATE_ID {
        return Some(TrayCommand::Update);
    }
    items.get(index)?.map(|(_, command)| command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_on_a_character_boundary() {
        let mut target = [0xFFFFu16; 4];
        copy(&mut target, "ab\u{1F50D}");
        assert_eq!(target, [97, 98, 0, 0]);
    }
}
