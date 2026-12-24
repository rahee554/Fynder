//! Notification area icon and its menu.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, FindWindowW, PostMessageW,
    SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenuEx, HICON, ICONINFO, MF_SEPARATOR, MF_STRING,
    SM_CXSMICON, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

use crate::events::TrayCommand;

const ICON_ID: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrayStatus {
    #[default]
    Idle,
    Busy,
    Paused,
}

pub(super) struct Tray {
    window: isize,
    callback: u32,
    icon: HICON,
    tooltip: String,
    pub status: TrayStatus,
    pub visible: bool,
}

impl Tray {
    pub fn new(window: HWND, callback: u32) -> Self {
        Self {
            window: window.0 as isize,
            callback,
            icon: HICON::default(),
            tooltip: "SwiftFind".into(),
            status: TrayStatus::Idle,
            visible: false,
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
            if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            } else {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
            }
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

    pub fn notify(&self, title: &str, text: &str) {
        if !self.visible {
            return;
        }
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
        let size = usize::try_from(size).unwrap_or(16).clamp(16, 128);
        let colour = if super::window::taskbar_dark_mode() { 0x00F2_F2F2 } else { 0x001F_1F1F };
        if let Some(icon) = create_icon(size, &magnifier(size, colour)) {
            let old = std::mem::replace(&mut self.icon, icon);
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
pub(super) fn show_menu(window: HWND, x: i32, y: i32, status: TrayStatus) -> Option<TrayCommand> {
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
    items.get(index)?.map(|(_, command)| command)
}

/// A magnifying glass as `size` x `size` premultiplied BGRA pixels, top row first.
fn magnifier(size: usize, rgb: u32) -> Vec<u32> {
    let s = size as f32;
    let (cx, cy, radius) = (0.42 * s, 0.42 * s, 0.29 * s);
    let half = (0.065 * s).max(0.9);
    let from = cx + radius * std::f32::consts::FRAC_1_SQRT_2;
    let to = 0.88 * s;
    let mut pixels = vec![0; size * size];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = ((i % size) as f32 + 0.5, (i / size) as f32 + 0.5);
        let ring = ((x - cx).hypot(y - cy) - radius).abs() - half;
        // The handle is a segment on the diagonal.
        let along = ((x + y) / 2.0).clamp(from, to);
        let handle = (x - along).hypot(y - along) - half * 1.25;
        let alpha = (0.5 - ring.min(handle)).clamp(0.0, 1.0);
        let premultiply = |shift: u32| ((((rgb >> shift) & 0xFF) as f32 * alpha) as u32) << shift;
        *pixel = (((alpha * 255.0) as u32) << 24) | premultiply(16) | premultiply(8) | premultiply(0);
    }
    pixels
}

fn create_icon(size: usize, pixels: &[u32]) -> Option<HICON> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: a top-down 32-bit section of size*size pixels is created, and exactly that many are
    // copied into it. Both bitmaps are deleted once the icon has its own copy.
    unsafe {
        let colour = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let mask_bits = vec![0u8; size.div_ceil(16) * 2 * size];
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, Some(mask_bits.as_ptr().cast()));
        let icon = if bits.is_null() || pixels.len() != size * size {
            None
        } else {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
            CreateIconIndirect(&ICONINFO {
                fIcon: true.into(),
                hbmColor: colour,
                hbmMask: mask,
                ..Default::default()
            })
            .ok()
        };
        let _ = DeleteObject(colour.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_lens_hole_ring_and_handle() {
        for size in [16, 20, 32] {
            let p = magnifier(size, 0x00FF_FFFF);
            let alpha =
                |f: f32, g: f32| p[(g * size as f32) as usize * size + (f * size as f32) as usize] >> 24;
            assert_eq!(alpha(0.42, 0.42), 0, "hole at {size}");
            assert!(alpha(0.42, 0.15) > 128, "ring at {size}");
            assert!(alpha(0.78, 0.78) > 128, "handle at {size}");
            assert_eq!(alpha(0.97, 0.03), 0, "corner at {size}");
            assert!(p.iter().all(|&c| (c & 0xFF) <= c >> 24), "premultiplied");
        }
    }

    #[test]
    fn long_text_is_cut_on_a_character_boundary() {
        let mut target = [0xFFFFu16; 4];
        copy(&mut target, "ab\u{1F50D}");
        assert_eq!(target, [97, 98, 0, 0]);
    }
}
