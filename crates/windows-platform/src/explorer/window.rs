//! Small wrappers over window queries. Only `text`, `set_text` and `send_key` send messages; they
//! time out and must never be used from the hook.
use crate::events::RawHwnd;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

const MESSAGE_TIMEOUT_MS: u32 = 300;
const MAX_NODES: usize = 1000;

pub fn hwnd(raw: RawHwnd) -> HWND {
    HWND(raw as *mut _)
}

pub fn raw(window: HWND) -> RawHwnd {
    window.0 as RawHwnd
}

/// Window class without allocating. Read from the kernel; does not involve the owning process.
pub struct Class {
    buf: [u8; 64],
    len: usize,
}

impl Class {
    pub fn of(window: HWND) -> Self {
        let mut wide = [0u16; 64];
        // SAFETY: the buffer is valid for its length; an invalid handle only yields 0.
        let len = unsafe { GetClassNameW(window, &mut wide) }.max(0) as usize;
        let mut buf = [0u8; 64];
        for (to, from) in buf.iter_mut().zip(&wide[..len]) {
            *to = u8::try_from(*from).ok().filter(u8::is_ascii).unwrap_or(b'?');
        }
        Self { buf, len }
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

/// One window of a flattened tree. `parent` indexes into the same list; the top window is first.
#[derive(Debug)]
pub struct Node {
    pub hwnd: RawHwnd,
    pub class: String,
    pub id: i32,
    pub parent: Option<usize>,
}

pub fn child(window: HWND) -> Option<HWND> {
    // SAFETY: plain query; failure is reported as an error.
    unsafe { GetWindow(window, GW_CHILD) }.ok()
}

pub fn next(window: HWND) -> Option<HWND> {
    // SAFETY: plain query; failure is reported as an error.
    unsafe { GetWindow(window, GW_HWNDNEXT) }.ok()
}

/// The window and its descendants, parents before children, bounded.
pub fn tree(top: HWND) -> Vec<Node> {
    let node = |window: HWND, parent| Node {
        hwnd: raw(window),
        class: Class::of(window).as_str().to_owned(),
        // SAFETY: plain query on any handle.
        id: unsafe { GetDlgCtrlID(window) },
        parent,
    };
    let mut nodes = vec![node(top, None)];
    let mut at = 0;
    while at < nodes.len() {
        let mut current = child(hwnd(nodes[at].hwnd));
        while let Some(window) = current {
            if nodes.len() >= MAX_NODES {
                return nodes;
            }
            nodes.push(node(window, Some(at)));
            current = next(window);
        }
        at += 1;
    }
    nodes
}

/// Visible top-level windows in z-order, front first.
pub fn top_level() -> Vec<HWND> {
    unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the Vec passed below, alive for the whole enumeration.
        let list = unsafe { &mut *(list.0 as *mut Vec<HWND>) };
        // SAFETY: plain query.
        if unsafe { IsWindowVisible(window) }.as_bool() {
            list.push(window);
        }
        true.into()
    }
    let mut list: Vec<HWND> = Vec::new();
    // SAFETY: the callback only uses `list` during this call.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize)) };
    list
}

fn send(window: HWND, message: u32, wparam: usize, lparam: isize) -> Option<usize> {
    let mut result = 0usize;
    // SAFETY: only system messages the OS marshals across processes are sent (WM_GETTEXT,
    // WM_SETTEXT, WM_KEYDOWN/UP); callers keep any buffer behind `lparam` alive across the call.
    let ok = unsafe {
        SendMessageTimeoutW(
            window,
            message,
            WPARAM(wparam),
            LPARAM(lparam),
            SMTO_ABORTIFHUNG,
            MESSAGE_TIMEOUT_MS,
            Some(&mut result),
        )
    };
    (ok.0 != 0).then_some(result)
}

pub fn text(window: HWND) -> Option<String> {
    let mut buf = vec![0u16; 2048];
    let len = send(window, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize)?;
    Some(String::from_utf16_lossy(&buf[..len.min(buf.len())]))
}

pub fn set_text(window: HWND, value: &str) -> bool {
    let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
    send(window, WM_SETTEXT, 0, wide.as_ptr() as isize) == Some(1)
}

/// Delivers a key straight to the window procedure, so a dialog never sees it as its own Enter.
pub fn send_key(window: HWND, key: u16) -> bool {
    send(window, WM_KEYDOWN, key as usize, 1).is_some()
}
