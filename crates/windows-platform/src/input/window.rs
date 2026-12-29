//! Helpers for the UI's own windows. Coordinates are physical pixels, so the process must be
//! per-monitor DPI aware (winit/Slint sets that).

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmFlush, DwmGetColorizationColor, DwmGetWindowAttribute,
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTONULL,
};
use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, SendInput, SetFocus, INPUT, INPUT_MOUSE, LASTINPUTINFO,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetCursorPos, GetForegroundWindow, GetShellWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible,
    MessageBoxW, SetForegroundWindow, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST, MB_ICONERROR, MB_OK, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_RESTORE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

use super::hook;
use crate::events::{RawHwnd, TypeHost, TypeTarget};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Self { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub bounds: Rect,
    /// Without the taskbar.
    pub work: Rect,
    /// 96 is 100 %.
    pub dpi: u32,
}

impl Monitor {
    /// Logical pixels to this monitor's physical pixels.
    pub fn scale(&self, logical: i32) -> i32 {
        ((i64::from(logical) * i64::from(self.dpi) + 48) / 96) as i32
    }
}

/// Keeps `start..start+size` inside `min..max`; the near edge wins if it does not fit.
fn clamp(start: i32, size: i32, min: i32, max: i32) -> i32 {
    start.min(max - size).max(min)
}

/// Horizontally centred, upper part of the work area.
pub fn place_center_top(work: Rect, w: i32, h: i32) -> (i32, i32) {
    let x = work.left + (work.right - work.left - w) / 2;
    let y = work.top + (work.bottom - work.top) * 18 / 100;
    (clamp(x, w, work.left, work.right), clamp(y, h, work.top, work.bottom))
}

/// Bottom-right corner inside `frame`, clamped to `work`.
pub fn bottom_right_in(frame: Rect, work: Rect, w: i32, h: i32, margin: i32) -> (i32, i32) {
    (
        clamp(frame.right - margin - w, w, work.left, work.right),
        clamp(frame.bottom - margin - h, h, work.top, work.bottom),
    )
}

pub(super) fn raw(hwnd: RawHwnd) -> HWND {
    HWND(hwnd as *mut c_void)
}

fn monitor(handle: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `info` carries its size.
    if !unsafe { GetMonitorInfoW(handle, &mut info) }.as_bool() {
        return None;
    }
    let (mut x, mut y) = (0, 0);
    // SAFETY: out parameters are locals.
    let dpi = unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    Some(Monitor {
        bounds: info.rcMonitor.into(),
        work: info.rcWork.into(),
        dpi: if dpi.is_ok() && x != 0 { x } else { 96 },
    })
}

pub fn monitor_rect_for_cursor() -> Option<Monitor> {
    let mut point = POINT::default();
    // SAFETY: out parameter is a local.
    unsafe {
        GetCursorPos(&mut point).ok()?;
        monitor(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST))
    }
}

/// The monitor that shows this point, `None` if there is none.
pub fn monitor_rect_for_point(x: i32, y: i32) -> Option<Monitor> {
    // SAFETY: plain call; a null handle is not used.
    let handle = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
    if handle.is_invalid() {
        None
    } else {
        monitor(handle)
    }
}

pub fn monitor_rect_for_window(hwnd: RawHwnd) -> Option<Monitor> {
    // SAFETY: an invalid handle yields the nearest (primary) monitor.
    monitor(unsafe { MonitorFromWindow(raw(hwnd), MONITOR_DEFAULTTONEAREST) })
}

/// The visible frame, without the invisible resize borders.
fn frame_bounds(hwnd: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    // SAFETY: the attribute is a RECT and its size is passed.
    let dwm = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    };
    if dwm.is_err() {
        // SAFETY: out parameter is a local.
        unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    }
    Some(rect.into())
}

/// Where to put a `w` x `h` overlay in the bottom-right corner of `target`.
pub fn place_bottom_right_of(target: RawHwnd, w: i32, h: i32, margin: i32) -> Option<(i32, i32)> {
    let frame = frame_bounds(raw(target))?;
    let work = monitor_rect_for_window(target)?.work;
    Some(bottom_right_in(frame, work, w, h, margin))
}

fn set_attribute<T>(hwnd: HWND, attribute: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE, value: T) {
    // SAFETY: `value` is the plain type the attribute takes, passed with its size.
    let _ =
        unsafe { DwmSetWindowAttribute(hwnd, attribute, (&value as *const T).cast(), size_of::<T>() as u32) };
}

/// Tool window (no taskbar button), topmost, rounded corners, shadow and a quiet border. Call once,
/// before the window is first shown.
pub fn style_overlay(hwnd: RawHwnd) {
    let window = raw(hwnd);
    let dark = system_dark_mode();
    // SAFETY: the window belongs to the caller; an invalid handle only makes the calls fail.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
        let style = (style & !(WS_EX_APPWINDOW.0 as isize)) | (WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize;
        SetWindowLongPtrW(window, GWL_EXSTYLE, style);
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        // One pixel of frame is what makes DWM draw a shadow under a borderless window.
        let margins = MARGINS { cyBottomHeight: 1, ..Default::default() };
        let _ = DwmExtendFrameIntoClientArea(window, &margins);
    }
    set_attribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
    set_attribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark));
    // COLORREF is 0x00BBGGRR.
    let border: u32 = if dark { 0x0045_3D39 } else { 0x00D8_D1CC };
    set_attribute(window, DWMWA_BORDER_COLOR, border);
}

/// A window that comes by itself: neither showing nor clicking it takes the keyboard from the program in
/// front.
pub fn set_no_activate(hwnd: RawHwnd) {
    // SAFETY: the window belongs to the caller; an invalid handle only makes the calls fail.
    unsafe {
        let style = GetWindowLongPtrW(raw(hwnd), GWL_EXSTYLE);
        SetWindowLongPtrW(raw(hwnd), GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as isize);
    }
}

/// Hides or shows without destroying the surface, so showing is instant. A cloaked window can still
/// have the focus: restore it elsewhere when hiding.
pub fn set_cloaked(hwnd: RawHwnd, cloaked: bool) {
    set_attribute(raw(hwnd), DWMWA_CLOAK, i32::from(cloaked));
}

/// Whether pictures of the screen show the window. Off only for the moment in which Fynder looks at what
/// is behind it.
pub fn set_captured(hwnd: RawHwnd, on: bool) {
    // SAFETY: the window belongs to the caller; an invalid handle only makes the calls fail.
    unsafe {
        let _ = SetWindowDisplayAffinity(raw(hwnd), if on { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE });
        if !on {
            // It counts from the next picture that Windows puts together.
            let _ = DwmFlush();
        }
    }
}

/// Takes the foreground for a window of this process, even from the background. Returns whether it
/// now has it.
pub fn activate(hwnd: RawHwnd) -> bool {
    let window = raw(hwnd);
    // SAFETY: handles are checked by the system; thread input is detached on the same path it was
    // attached.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        if GetForegroundWindow() == window {
            return true;
        }
        if SetForegroundWindow(window).as_bool() && GetForegroundWindow() == window {
            return true;
        }
        // An empty mouse move makes us the last to send input, which is one of the conditions for
        // taking the foreground, without the side effects of the usual Alt press.
        let nudge = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
        SendInput(&[nudge], size_of::<INPUT>() as i32);
        let foreground = GetForegroundWindow();
        let other = GetWindowThreadProcessId(foreground, None);
        let own = GetCurrentThreadId();
        let attach = other != 0 && other != own && !IsHungAppWindow(foreground).as_bool();
        let attached = attach && AttachThreadInput(own, other, true).as_bool();
        let _ = BringWindowToTop(window);
        let _ = SetForegroundWindow(window);
        let _ = SetFocus(Some(window));
        if attached {
            let _ = AttachThreadInput(own, other, false);
        }
        GetForegroundWindow() == window
    }
}

/// Mouse position in physical pixels.
pub fn cursor() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: out parameter is a local.
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some((point.x, point.y))
}

/// The window that has the keyboard, 0 if none.
pub fn foreground() -> RawHwnd {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() }.0 as isize
}

static PREVIOUS: AtomicIsize = AtomicIsize::new(0);

/// The front window if it is an Explorer window, with its title.
pub fn explorer_in_front() -> Option<(RawHwnd, String)> {
    // SAFETY: no preconditions.
    let front = unsafe { GetForegroundWindow() };
    let mut class = [0; 64];
    if !hook::class_is(hook::class_name(front, &mut class), "CabinetWClass") {
        return None;
    }
    let mut title = [0; 512];
    // SAFETY: the buffer is passed with its length. For a window of another process this reads the
    // stored title and sends no message.
    let len = unsafe { GetWindowTextW(front, &mut title) };
    let len = usize::try_from(len).unwrap_or(0).min(title.len());
    Some((front.0 as RawHwnd, String::from_utf16_lossy(&title[..len])))
}

/// The front window if it shows a folder: Explorer or the desktop.
pub fn folder_in_front() -> Option<TypeTarget> {
    // SAFETY: no preconditions.
    let front = unsafe { GetForegroundWindow() };
    let mut buffer = [0; 64];
    let host = folder_host(hook::class_name(front, &mut buffer))?;
    Some(TypeTarget { host, top: front.0 as RawHwnd, list: 0 })
}

fn folder_host(class: &[u16]) -> Option<TypeHost> {
    let is = |names: [&str; 2]| names.iter().any(|name| hook::class_is(class, name));
    if is(["CabinetWClass", "ExploreWClass"]) {
        Some(TypeHost::Explorer)
    } else {
        is(["Progman", "WorkerW"]).then_some(TypeHost::Desktop)
    }
}

/// Call before showing the launcher. Our own overlays are not recorded, our normal windows are.
pub fn remember_foreground() {
    // SAFETY: plain queries.
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let overlay = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        if !window.is_invalid() && !(pid == GetCurrentProcessId() && overlay) {
            PREVIOUS.store(window.0 as isize, Ordering::Relaxed);
        }
    }
}

/// Gives the focus back to the remembered window, once.
pub fn restore_foreground() -> bool {
    let window = raw(PREVIOUS.swap(0, Ordering::Relaxed));
    // SAFETY: a stale handle or a window that was closed meanwhile is not visible.
    !window.is_invalid()
        && unsafe { IsWindowVisible(window).as_bool() && SetForegroundWindow(window).as_bool() }
}

/// Gives the keyboard to the desktop, for when no other window is known.
pub fn focus_desktop() {
    // SAFETY: plain calls; a missing shell window is refused by the system.
    let _ = unsafe { SetForegroundWindow(GetShellWindow()) };
}

/// Whether the window belongs to this process. No window counts as ours: nobody else has it.
pub fn is_own(hwnd: RawHwnd) -> bool {
    let mut process = 0;
    // SAFETY: a stale handle gives 0.
    unsafe { GetWindowThreadProcessId(raw(hwnd), Some(&mut process)) };
    process == 0 || process == std::process::id()
}

/// Whether this process shows a window of Windows itself, such as the progress of a file operation,
/// "Replace or skip files" or Properties. Fynder's own windows are not counted: they are all made by
/// winit.
pub fn own_dialog_shown() -> bool {
    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> windows::core::BOOL {
        // SAFETY: plain queries with buffers that are passed with their sizes; `found` points to the
        // flag of the caller, which waits for this.
        unsafe {
            let (mut process, mut cloaked) = (0, 0u32);
            GetWindowThreadProcessId(hwnd, Some(&mut process));
            if process != GetCurrentProcessId() || !IsWindowVisible(hwnd).as_bool() {
                return true.into();
            }
            let read = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
            let mut buffer = [0; 64];
            let class = super::hook::class_name(hwnd, &mut buffer);
            let winit = ["Window Class", "Winit Thread Event Target"];
            if (read.is_ok() && cloaked != 0) || winit.iter().any(|name| super::hook::class_is(class, name)) {
                return true.into();
            }
            *(found.0 as *mut bool) = true;
        }
        false.into()
    }
    let mut found = false;
    // SAFETY: the callback uses the flag only while this call runs. An error means that the callback
    // stopped the walk.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM((&raw mut found) as isize)) };
    found
}

/// How long no key was pressed and the mouse not moved, in this session.
pub fn input_idle() -> Duration {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `last` is sized as required.
    if !unsafe { GetLastInputInfo(&mut last) }.as_bool() {
        return Duration::ZERO;
    }
    // Both count milliseconds since the start of Windows and wrap together.
    // SAFETY: plain query.
    Duration::from_millis(u64::from(unsafe { GetTickCount() }.wrapping_sub(last.dwTime)))
}

/// A full-screen game, video or presentation is in front.
pub fn is_fullscreen_foreground() -> bool {
    // SAFETY: plain query.
    if unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|state| [QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE].contains(&state))
    {
        return true;
    }
    // SAFETY: plain query.
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return false;
    }
    let mut buffer = [0; 64];
    let class = super::hook::class_name(window, &mut buffer);
    // The desktop covers the screen by nature.
    if ["Progman", "WorkerW"].iter().any(|name| super::hook::class_is(class, name)) {
        return false;
    }
    // A maximised window can also reach every edge, but it has a title bar.
    // SAFETY: plain query.
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32;
    if style & WS_CAPTION.0 == WS_CAPTION.0 {
        return false;
    }
    let mut rect = RECT::default();
    // SAFETY: out parameter is a local.
    if unsafe { GetWindowRect(window, &mut rect) }.is_err() {
        return false;
    }
    monitor_rect_for_window(window.0 as isize).is_some_and(|m| covers(rect.into(), m.bounds))
}

fn covers(window: Rect, monitor: Rect) -> bool {
    window.left <= monitor.left
        && window.top <= monitor.top
        && window.right >= monitor.right
        && window.bottom >= monitor.bottom
}

/// Gives freed heap blocks and idle memory back to Windows; pages come back on use. For after the UI
/// is hidden.
pub fn release_memory() {
    // HEAP_OPTIMIZE_RESOURCES_INFORMATION: version 1, no flags.
    let wanted = [1u32, 0];
    // SAFETY: no heap means all heaps of this process, the information is a local of the size given,
    // and the pseudo handle is this process.
    unsafe {
        let _ = HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some((&raw const wanted).cast()),
            size_of_val(&wanted),
        );
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Fynder");
/// What the user switched off in the Task Manager or the Windows settings. The first byte is odd then.
const APPROVED_KEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");

fn autostart_command() -> Result<String> {
    let exe = std::env::current_exe()
        .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
    Ok(format!("\"{}\" --background", exe.display()))
}

/// Start with Windows for this user.
pub fn set_autostart(enabled: bool) -> Result<()> {
    if !enabled {
        // SAFETY: static strings.
        let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE) };
        return if result == ERROR_FILE_NOT_FOUND { Ok(()) } else { result.ok() };
    }
    let value: Vec<u8> =
        super::wide(&autostart_command()?).iter().flat_map(|unit| unit.to_le_bytes()).collect();
    let mut key = HKEY::default();
    // SAFETY: the key is closed below; the value slice carries its own length.
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()?;
        let set = RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(&value));
        let _ = RegCloseKey(key);
        // Without a value here the entry counts as allowed.
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED_KEY, RUN_VALUE);
        set.ok()
    }
}

fn autostart_blocked() -> bool {
    let mut state = [0u8; 16];
    let mut size = state.len() as u32;
    // SAFETY: the buffer is passed with its size in bytes.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED_KEY,
            RUN_VALUE,
            RRF_RT_REG_BINARY,
            None,
            Some(state.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    read.is_ok() && state[0] & 1 == 1
}

/// Whether this executable is set to start with Windows.
pub fn autostart_enabled() -> bool {
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    // SAFETY: the buffer is passed with its size in bytes.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if read.is_err() {
        return false;
    }
    let len = buffer.iter().position(|&u| u == 0).unwrap_or(buffer.len());
    let stored = String::from_utf16_lossy(&buffer[..len]);
    autostart_command().is_ok_and(|ours| ours.eq_ignore_ascii_case(&stored)) && !autostart_blocked()
}

fn light_theme(value: PCWSTR) -> bool {
    let mut data = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: a DWORD buffer with its size.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    read.is_err() || data != 0
}

/// Whether apps are to be dark.
pub fn system_dark_mode() -> bool {
    !light_theme(w!("AppsUseLightTheme"))
}

/// Accent colour as red, green, blue.
pub fn system_accent() -> Option<(u8, u8, u8)> {
    let mut argb = 0;
    let mut opaque = Default::default();
    // SAFETY: out parameters are locals.
    unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) }.ok()?;
    Some(((argb >> 16) as u8, (argb >> 8) as u8, argb as u8))
}

/// A message box for an error that has no window to appear in. Blocks until it is closed.
pub fn error_box(title: &str, text: &str) {
    let (title, text) = (super::wide(title), super::wide(text));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONERROR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect { left, top, right, bottom }
    }

    #[test]
    fn centre_top_on_a_monitor_left_of_the_primary() {
        let work = rect(-1920, -200, 0, 840);
        assert_eq!(place_center_top(work, 620, 400), (-1270, -13));
        // Too tall or wide: stays at the near edges.
        assert_eq!(place_center_top(work, 3000, 2000), (-1920, -200));
    }

    #[test]
    fn bottom_right_inside_the_frame_clamped_to_the_work_area() {
        let work = rect(0, 0, 1920, 1040);
        let inside = rect(100, 100, 1100, 800);
        assert_eq!(bottom_right_in(inside, work, 400, 300, 12), (688, 488));
        // Window hanging off the right and bottom edges.
        let off = rect(1500, 800, 2300, 1300);
        assert_eq!(bottom_right_in(off, work, 400, 300, 12), (1520, 740));
        // Narrow window near the left edge.
        let narrow = rect(-300, 0, 100, 200);
        assert_eq!(bottom_right_in(narrow, work, 400, 300, 12), (0, 0));
        // Negative coordinates.
        let left = rect(-2560, 0, 0, 1400);
        assert_eq!(bottom_right_in(rect(-2000, 100, -1000, 900), left, 400, 300, 12), (-1412, 588));
    }

    #[test]
    fn dpi_scaling_rounds() {
        let m = Monitor { bounds: Rect::default(), work: Rect::default(), dpi: 144 };
        assert_eq!((m.scale(620), m.scale(1)), (930, 2));
    }

    #[test]
    fn full_screen_needs_every_edge() {
        let screen = rect(0, 0, 1920, 1080);
        assert!(covers(rect(-8, -8, 1928, 1088), screen));
        assert!(!covers(rect(0, 0, 1920, 1040), screen));
    }

    /// Manual: `cargo test -p windows-platform -- --ignored --nocapture manual_window`
    /// Writes and removes the Fynder value under HKCU Run and reads it back, then prints theme,
    /// accent and monitor. `style_overlay`, `activate`, `set_cloaked` and focus restore need a
    /// real window and are to be checked in the app.
    #[test]
    #[ignore = "writes to the registry"]
    fn manual_window() {
        let before = autostart_enabled();
        set_autostart(true).expect("enable");
        assert!(autostart_enabled());
        set_autostart(false).expect("disable");
        set_autostart(false).expect("disable twice");
        assert!(!autostart_enabled());
        if before {
            set_autostart(true).expect("restore");
        }
        println!(
            "dark={} accent={:?} monitor={:?} fullscreen={}",
            system_dark_mode(),
            system_accent(),
            monitor_rect_for_cursor(),
            is_fullscreen_foreground()
        );
    }
}
