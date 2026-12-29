//! The frame of the big windows without its title bar: the content goes up to the upper edge and draws the
//! three buttons itself, in the colours of the theme. Moving, sizing, double click, the menu of the window
//! and the snap layouts of Windows 11 stay those of Windows, because it is told where the bar and the
//! buttons are.

use std::cell::{Cell, RefCell};

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetActiveWindow, TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SHAppBarMessage, SetWindowSubclass, ABE_BOTTOM, ABE_LEFT,
    ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnableMenuItem, GetClientRect, GetSystemMenu, GetWindowRect, IsZoomed, PostMessageW, SetMenuDefaultItem,
    SetWindowPos, TrackPopupMenu, HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP,
    MENU_ITEM_FLAGS, MF_BYCOMMAND, MF_ENABLED, MF_GRAYED, NCCALCSIZE_PARAMS, SC_CLOSE, SC_MAXIMIZE,
    SC_MINIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE, SM_CXPADDEDBORDER, SM_CYSIZEFRAME, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, TPM_RETURNCMD, WM_DPICHANGED, WM_NCACTIVATE,
    WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP,
    WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_NCRBUTTONUP, WM_SIZE, WM_SYSCOMMAND, WS_CAPTION, WS_EX_APPWINDOW,
    WS_THICKFRAME,
};

use super::window::raw;
use crate::events::RawHwnd;

/// Height of the bar and width of a button, in logical pixels. The same numbers are in
/// `ui/components/caption.slint`.
const BAR: i32 = 32;
const BUTTON: i32 = 46;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

/// What the drawn bar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caption {
    pub over: Option<Button>,
    /// The button under the pointer is held down.
    pub down: bool,
    pub active: bool,
    pub maximized: bool,
}

struct Frame {
    now: Cell<Caption>,
    pressed: Cell<Option<Button>>,
    changed: Box<dyn Fn(Caption)>,
}

impl Frame {
    fn set(&self, next: Caption) {
        if self.now.replace(next) != next {
            (self.changed)(next);
        }
    }

    fn point(&self, over: Option<Button>) {
        let down = over.is_some() && over == self.pressed.get();
        self.set(Caption { over, down, ..self.now.get() });
    }
}

/// Takes the title bar away from a window of this thread. `changed` is called while Windows waits for an
/// answer: it only passes the state on. Doing it twice is harmless. Returns whether it was done now.
pub fn install(hwnd: RawHwnd, changed: impl Fn(Caption) + 'static) -> bool {
    let window = raw(hwnd);
    // Windows has a call that asks for this, but only in a library that Fynder does not load.
    if hwnd == 0 || DONE.with_borrow(|done| done.contains(&hwnd)) {
        return false;
    }
    // SAFETY: the window belongs to this thread. The box is freed when the window is destroyed.
    unsafe {
        let frame = Box::into_raw(Box::new(Frame {
            now: Cell::default(),
            pressed: Cell::default(),
            changed: Box::new(changed),
        }));
        if !SetWindowSubclass(window, Some(proc), ID, frame as usize).as_bool() {
            drop(Box::from_raw(frame));
            return false;
        }
        DONE.with_borrow_mut(|done| done.push(hwnd));
        // The size is counted again, without the bar.
        let _ = SetWindowPos(
            window,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let maximized = IsZoomed(window).as_bool();
        let active = GetActiveWindow() == window;
        (*frame).set(Caption { maximized, active, ..Caption::default() });
    }
    true
}

/// How much higher the content of a window is without its title bar, in physical pixels. Whoever sets the
/// size of the content gets that much more.
pub fn gained(hwnd: RawHwnd) -> i32 {
    let mut rect = RECT::default();
    // SAFETY: an invalid handle has a dpi of 0, which the call refuses.
    unsafe {
        let _ = AdjustWindowRectExForDpi(
            &mut rect,
            WS_CAPTION | WS_THICKFRAME,
            false,
            WS_EX_APPWINDOW,
            GetDpiForWindow(raw(hwnd)),
        );
    }
    -rect.top
}

/// The look of the frame. `glass`: what is behind the window shows through where its content is not opaque,
/// blurred by Windows and always up to date. Returns whether this Windows can do that (Windows 11 22H2).
pub fn dress(hwnd: RawHwnd, dark: bool, glass: bool) -> bool {
    let window = raw(hwnd);
    let set = |attribute: DWMWINDOWATTRIBUTE, value: i32| {
        // SAFETY: all these attributes are 4 bytes, passed with their size.
        unsafe { DwmSetWindowAttribute(window, attribute, (&raw const value).cast(), 4) }.is_ok()
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark));
    let behind = set(DWMWA_SYSTEMBACKDROP_TYPE, if glass { DWMSBT_TRANSIENTWINDOW.0 } else { DWMSBT_NONE.0 });
    let glass = glass && behind;
    // The whole window is frame, so that the glass is behind all of it.
    let all = if glass { -1 } else { 0 };
    let margins = MARGINS { cxLeftWidth: all, cxRightWidth: all, cyTopHeight: all, cyBottomHeight: all };
    // SAFETY: the window belongs to the caller; an invalid handle only makes the call fail.
    let _ = unsafe { DwmExtendFrameIntoClientArea(window, &margins) };
    glass
}

const ID: usize = 0x4659;

thread_local! {
    /// The windows of this thread that are done.
    static DONE: RefCell<Vec<RawHwnd>> = const { RefCell::new(Vec::new()) };
}

/// Which part of the bar is at a place. `x` and `y` count from the corner of the content.
fn part(x: i32, y: i32, width: i32, scale: impl Fn(i32) -> i32, edge: i32) -> Option<u32> {
    if y < edge {
        return Some(HTTOP);
    }
    if y >= scale(BAR) || y < 0 {
        return None;
    }
    let button = scale(BUTTON);
    Some(match (width - 1 - x).div_euclid(button) {
        0 => HTCLOSE,
        1 => HTMAXBUTTON,
        2 => HTMINBUTTON,
        _ => HTCAPTION,
    })
}

fn button(part: u32) -> Option<Button> {
    match part {
        HTMINBUTTON => Some(Button::Minimize),
        HTMAXBUTTON => Some(Button::Maximize),
        HTCLOSE => Some(Button::Close),
        _ => None,
    }
}

fn point(lparam: LPARAM) -> POINT {
    POINT { x: i32::from(lparam.0 as i16), y: i32::from((lparam.0 >> 16) as i16) }
}

fn thickness(dpi: u32) -> i32 {
    // SAFETY: plain queries.
    unsafe { GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) }
}

/// A taskbar that hides itself comes when the pointer touches its edge. A window that fills the screen to
/// the last pixel would keep it from that, so one row stays free.
fn leave_taskbar(window: HWND, rect: &mut RECT) {
    // SAFETY: plain queries; the structures are locals of the right size.
    unsafe {
        let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let nearest = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let mut bar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
        let hides = SHAppBarMessage(ABM_GETSTATE, &mut bar) & ABS_AUTOHIDE as usize != 0;
        if !hides || !GetMonitorInfoW(nearest, &mut screen).as_bool() {
            return;
        }
        for edge in [ABE_LEFT, ABE_TOP, ABE_RIGHT, ABE_BOTTOM] {
            (bar.uEdge, bar.rc) = (edge, screen.rcMonitor);
            if SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut bar) != 0 {
                keep_free(rect, &screen.rcMonitor, edge);
            }
        }
    }
}

fn keep_free(rect: &mut RECT, screen: &RECT, edge: u32) {
    match edge {
        ABE_LEFT => rect.left = rect.left.max(screen.left + 1),
        ABE_TOP => rect.top = rect.top.max(screen.top + 1),
        ABE_RIGHT => rect.right = rect.right.min(screen.right - 1),
        _ => rect.bottom = rect.bottom.min(screen.bottom - 1),
    }
}

/// Does what a click on the button does, for programs that read the screen.
pub fn press(hwnd: RawHwnd, button: Button) {
    // SAFETY: plain query.
    let zoomed = unsafe { IsZoomed(raw(hwnd)) }.as_bool();
    command(raw(hwnd), what(button, zoomed));
}

fn what(button: Button, zoomed: bool) -> u32 {
    match button {
        Button::Minimize => SC_MINIMIZE,
        Button::Maximize if zoomed => SC_RESTORE,
        Button::Maximize => SC_MAXIMIZE,
        Button::Close => SC_CLOSE,
    }
}

fn command(window: HWND, what: u32) {
    // SAFETY: posts a message to our own window.
    let _ = unsafe { PostMessageW(Some(window), WM_SYSCOMMAND, WPARAM(what as usize), LPARAM(0)) };
}

/// The menu that a right click on a title bar opens.
fn menu(window: HWND, at: POINT) {
    // SAFETY: the menu belongs to the window and is not kept.
    unsafe {
        let menu = GetSystemMenu(window, false);
        let zoomed = IsZoomed(window).as_bool();
        let entry = |id: u32, on: bool| {
            let state: MENU_ITEM_FLAGS = if on { MF_ENABLED } else { MF_GRAYED };
            let _ = EnableMenuItem(menu, id, MF_BYCOMMAND | state);
        };
        entry(SC_RESTORE, zoomed);
        entry(SC_MOVE, !zoomed);
        entry(SC_SIZE, !zoomed);
        entry(SC_MINIMIZE, true);
        entry(SC_MAXIMIZE, !zoomed);
        entry(SC_CLOSE, true);
        let _ = SetMenuDefaultItem(menu, SC_CLOSE, 0);
        let chosen: BOOL = TrackPopupMenu(menu, TPM_RETURNCMD, at.x, at.y, None, window, None);
        if chosen.0 != 0 {
            command(window, chosen.0 as u32);
        }
    }
}

unsafe extern "system" fn proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: `data` is the box from `install`, which lives until WM_NCDESTROY. The other pointers are
    // those that Windows documents for each message.
    unsafe {
        let pass = || DefSubclassProc(window, message, wparam, lparam);
        let frame = &*(data as *const Frame);
        match message {
            WM_NCCALCSIZE if wparam.0 != 0 => {
                let rect = lparam.0 as *mut NCCALCSIZE_PARAMS;
                let top = (*rect).rgrc[0].top;
                let answer = pass();
                // A maximised window reaches over the edges of the screen by its border.
                if IsZoomed(window).as_bool() {
                    (*rect).rgrc[0].top = top + thickness(GetDpiForWindow(window));
                    leave_taskbar(window, &mut (*rect).rgrc[0]);
                } else {
                    (*rect).rgrc[0].top = top;
                }
                answer
            }
            WM_NCHITTEST => {
                let answer = pass();
                if answer.0 != HTCLIENT as isize {
                    return answer;
                }
                let mut at = point(lparam);
                let mut client = RECT::default();
                if !ScreenToClient(window, &mut at).as_bool() || GetClientRect(window, &mut client).is_err() {
                    return answer;
                }
                let dpi = GetDpiForWindow(window) as i32;
                let scale = |v: i32| (v * dpi + 48) / 96;
                let edge = if IsZoomed(window).as_bool() { 0 } else { scale(5) };
                LRESULT(part(at.x, at.y, client.right, scale, edge).unwrap_or(HTCLIENT) as isize)
            }
            WM_NCMOUSEMOVE => {
                let over = button(wparam.0 as u32);
                if over.is_some() && frame.now.get().over.is_none() {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut track);
                }
                frame.point(over);
                pass()
            }
            WM_NCMOUSELEAVE => {
                frame.pressed.set(None);
                frame.point(None);
                pass()
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                let over = button(wparam.0 as u32);
                frame.pressed.set(over);
                frame.point(over);
                // Windows would draw its own buttons and wait for the release by itself.
                if over.is_some() {
                    LRESULT(0)
                } else {
                    pass()
                }
            }
            WM_NCLBUTTONUP => {
                let over = button(wparam.0 as u32);
                let pressed = frame.pressed.take();
                frame.point(over);
                let Some(button) = over else { return pass() };
                if pressed == over {
                    command(window, what(button, IsZoomed(window).as_bool()));
                }
                LRESULT(0)
            }
            WM_NCRBUTTONUP if wparam.0 == HTCAPTION as usize => {
                menu(window, point(lparam));
                LRESULT(0)
            }
            WM_NCACTIVATE => {
                frame.set(Caption { active: wparam.0 != 0, ..frame.now.get() });
                pass()
            }
            WM_SIZE => {
                let maximized = IsZoomed(window).as_bool();
                // A button that was clicked is somewhere else now.
                frame.set(Caption { maximized, over: None, down: false, ..frame.now.get() });
                pass()
            }
            WM_DPICHANGED => {
                // winit adds a title bar to the size it counts. Windows named the right one.
                let wanted = *(lparam.0 as *const RECT);
                let answer = pass();
                let mut rect = RECT::default();
                if !IsZoomed(window).as_bool() && GetWindowRect(window, &mut rect).is_ok() {
                    let _ = SetWindowPos(
                        window,
                        None,
                        0,
                        0,
                        rect.right - rect.left,
                        wanted.bottom - wanted.top,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                answer
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(window, Some(proc), ID);
                DONE.with_borrow_mut(|done| done.retain(|&w| w != window.0 as RawHwnd));
                drop(Box::from_raw(data as *mut Frame));
                pass()
            }
            _ => pass(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_has_its_parts() {
        for percent in [100, 125, 150, 200] {
            let scale = |v: i32| v * percent / 100;
            let width = scale(960);
            let at = |x: i32, y: i32| part(x, y, width, scale, scale(5));
            assert_eq!(at(scale(100), scale(16)), Some(HTCAPTION));
            assert_eq!(at(width - 1, scale(16)), Some(HTCLOSE));
            assert_eq!(at(width - scale(BUTTON), scale(16)), Some(HTCLOSE));
            assert_eq!(at(width - scale(BUTTON) - 1, scale(16)), Some(HTMAXBUTTON));
            assert_eq!(at(width - scale(2 * BUTTON) - 1, scale(16)), Some(HTMINBUTTON));
            assert_eq!(at(width - scale(3 * BUTTON) - 1, scale(16)), Some(HTCAPTION));
            // The upper edge sizes the window, also above the buttons.
            assert_eq!(at(width - 1, 0), Some(HTTOP));
            // Below the bar everything belongs to the content.
            assert_eq!(at(scale(100), scale(BAR)), None);
            // Maximised there is no edge.
            assert_eq!(part(width - 1, 0, width, scale, 0), Some(HTCLOSE));
        }
    }

    #[test]
    fn a_button_is_down_only_under_the_pointer() {
        let frame = Frame { now: Cell::default(), pressed: Cell::default(), changed: Box::new(|_| {}) };
        frame.pressed.set(Some(Button::Close));
        frame.point(Some(Button::Close));
        assert!(frame.now.get().down);
        frame.point(Some(Button::Maximize));
        assert_eq!((frame.now.get().over, frame.now.get().down), (Some(Button::Maximize), false));
        frame.point(None);
        assert_eq!(frame.now.get(), Caption::default());
    }

    #[test]
    fn a_taskbar_that_hides_can_come_back() {
        let screen = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
        let mut rect = screen;
        keep_free(&mut rect, &screen, ABE_BOTTOM);
        keep_free(&mut rect, &screen, ABE_LEFT);
        assert_eq!(rect, RECT { left: -1919, top: 0, right: 0, bottom: 1079 });
        // Not taken twice where Windows left room already.
        keep_free(&mut rect, &screen, ABE_BOTTOM);
        assert_eq!(rect.bottom, 1079);
    }

    #[test]
    fn places_left_of_the_first_screen_are_negative() {
        let packed = LPARAM(((-7i16 as u16 as isize) << 16) | (-1200i16 as u16 as isize));
        assert_eq!((point(packed).x, point(packed).y), (-1200, -7));
    }
}
