//! The small label under the pointer while files are dragged: what will happen, and the key for the other.
use std::cell::Cell;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetDC,
    GetTextExtentPoint32W, InvalidateRect, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TextOutW,
    UpdateWindow, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, FW_NORMAL, FW_SEMIBOLD, HDC,
    HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SetLayeredWindowAttributes, SetWindowPos,
    ShowWindow, HWND_TOPMOST, LWA_ALPHA, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND, WM_PAINT,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::input::window;

const CLASS: PCWSTR = w!("Fynder.DragLabel");
/// Below the text that Explorer itself shows beside the pointer.
const BELOW: i32 = 54;
const PAD: i32 = 9;

/// What the label says: the action, and the way to the other one.
pub(super) type Text = (&'static str, &'static str);

/// `effect`: what the program under the pointer would do now. `None`: it takes no files, and the pointer
/// of Windows says so.
pub(super) fn text_for(effect: DROPEFFECT, asks: bool) -> Option<Text> {
    if effect.0 & (DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0) == 0 {
        None
    } else if asks {
        Some(("Copy or move", "Let go to choose"))
    } else if effect.0 & DROPEFFECT_MOVE.0 != 0 {
        Some(("Move", "Hold Ctrl to copy"))
    } else if effect.0 & DROPEFFECT_COPY.0 != 0 {
        Some(("Copy", "Hold Shift to move"))
    } else {
        Some(("Make a shortcut", "Let go of Ctrl and Shift to choose otherwise"))
    }
}

thread_local! {
    /// What is on the label, and the scale of its screen in percent. Only one drag runs at a time.
    static SHOWN: Cell<(Option<Text>, i32)> = const { Cell::new((None, 100)) };
}

/// Belongs to the thread of the drag. Without a window (it could not be made) nothing is shown.
pub(super) struct Label(HWND);

impl Label {
    pub fn new() -> Option<Label> {
        // SAFETY: standard window creation with constant strings; a class that is there already is used again.
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: module.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
            // Transparent: the drag looks through it for the window below.
            let style =
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let window = CreateWindowExW(
                style,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(module.into()),
                None,
            )
            .ok()?;
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), 242, LWA_ALPHA);
            // Older Windows has square corners.
            let round = DWMWCP_ROUNDSMALL;
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round).cast(),
                size_of_val(&round) as u32,
            );
            SHOWN.set((None, 100));
            Some(Label(window))
        }
    }

    /// Follows the pointer.
    pub fn show(&self, text: Option<Text>) {
        let Some(((x, y), text)) = window::cursor().zip(text) else {
            SHOWN.set((None, 100));
            // SAFETY: our own window.
            let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
            return;
        };
        let monitor = window::monitor_rect_for_point(x, y);
        let scale = monitor.map_or(100, |m| m.scale(100));
        let changed = SHOWN.replace((Some(text), scale)) != (Some(text), scale);
        let (width, height) = measure(self.0, text, scale);
        let (mut left, mut top) = (x + 14 * scale / 100, y + BELOW * scale / 100);
        if let Some(m) = monitor {
            left = left.min(m.bounds.right - width);
            // At the lower edge it goes above the pointer.
            if top + height > m.bounds.bottom {
                top = y - height - 14 * scale / 100;
            }
        }
        // SAFETY: our own window; it is painted here, as nobody else handles its messages in time.
        unsafe {
            let _ = SetWindowPos(
                self.0,
                Some(HWND_TOPMOST),
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            if changed {
                let _ = InvalidateRect(Some(self.0), None, false);
            }
            let _ = UpdateWindow(self.0);
        }
    }
}

impl Drop for Label {
    fn drop(&mut self) {
        // SAFETY: made by this thread, destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// The two lines: height of the letters, weight, colour.
const LINES: [(i32, i32, u32); 2] =
    [(13, FW_SEMIBOLD.0 as i32, 0x00FF_FFFF), (12, FW_NORMAL.0 as i32, 0x00C8_C2BE)];
const BACK: u32 = 0x0030_2B29;

fn font(line: usize, scale: i32) -> HFONT {
    let (size, weight, _) = LINES[line];
    // SAFETY: a constant name; the caller deletes the font.
    unsafe {
        CreateFontW(
            -(size * scale / 100),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

/// Goes through the two lines: calls `each` with the line, its text and its size.
fn lines(dc: HDC, text: Text, scale: i32, mut each: impl FnMut(usize, &[u16], SIZE)) {
    for (i, part) in [text.0, text.1].into_iter().enumerate() {
        let part: Vec<u16> = part.encode_utf16().collect();
        let font = font(i, scale);
        let mut size = SIZE::default();
        // SAFETY: a live device context; the font is taken out again before it is deleted.
        unsafe {
            let before = SelectObject(dc, font.into());
            let _ = GetTextExtentPoint32W(dc, &part, &mut size);
            each(i, &part, size);
            SelectObject(dc, before);
            let _ = DeleteObject(font.into());
        }
    }
}

fn measure(window: HWND, text: Text, scale: i32) -> (i32, i32) {
    let (mut width, mut height) = (0, 0);
    // SAFETY: the device context of our own window, given back below.
    let dc = unsafe { GetDC(Some(window)) };
    lines(dc, text, scale, |_, _, size| {
        width = width.max(size.cx);
        height += size.cy;
    });
    // SAFETY: from GetDC above.
    unsafe { ReleaseDC(Some(window), dc) };
    (width + 2 * PAD * scale / 100, height + 12 * scale / 100)
}

unsafe extern "system" fn proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: painting in answer to WM_PAINT; everything made here is freed here.
            unsafe {
                let dc = BeginPaint(window, &mut paint);
                let brush = CreateSolidBrush(COLORREF(BACK));
                FillRect(dc, &RECT { left: 0, top: 0, right: 4_000, bottom: 1_000 }, brush);
                let _ = DeleteObject(brush.into());
                if let (Some(text), scale) = SHOWN.get() {
                    SetBkMode(dc, TRANSPARENT);
                    let mut y = 5 * scale / 100;
                    lines(dc, text, scale, |i, part, size| {
                        SetTextColor(dc, COLORREF(LINES[i].2));
                        let _ = TextOutW(dc, PAD * scale / 100, y, part);
                        y += size.cy;
                    });
                }
                let _ = EndPaint(window, &paint);
            }
            LRESULT(0)
        }
        // SAFETY: the unchanged arguments.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::DROPEFFECT_NONE;

    #[test]
    fn it_says_what_happens_and_how_to_change_it() {
        assert_eq!(text_for(DROPEFFECT_NONE, false), None);
        assert_eq!(text_for(DROPEFFECT_COPY, false), Some(("Copy", "Hold Shift to move")));
        assert_eq!(text_for(DROPEFFECT_MOVE, false), Some(("Move", "Hold Ctrl to copy")));
        assert_eq!(text_for(DROPEFFECT_MOVE, true).map(|t| t.0), Some("Copy or move"));
    }

    /// The size fits the text at every scale of the screen.
    #[test]
    fn it_fits_the_text() {
        let label = Label::new().expect("a window");
        for scale in [100, 150] {
            for text in [("Copy", "Hold Shift to move"), ("Move", "Hold Ctrl to copy")] {
                let (width, height) = measure(label.0, text, scale);
                assert!(width > 90 * scale / 100 && width < 220 * scale / 100, "{width}");
                assert!(height > 30 * scale / 100 && height < 60 * scale / 100, "{height}");
            }
        }
    }
}
