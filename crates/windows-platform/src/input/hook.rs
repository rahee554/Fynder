//! The low-level hooks. Everything here runs on the input thread and must return at once: Windows
//! drops a hook that is slow, and every key press on the desktop waits for it. Keys are never logged.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crossbeam_channel::Sender;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, GetKeyboardLayout, ToUnicodeEx, VIRTUAL_KEY, VK_CAPITAL, VK_CONTROL,
    VK_LWIN, VK_MENU, VK_RMENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, PostMessageW, HC_ACTION,
    KBDLLHOOKSTRUCT, LLKHF_INJECTED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEHWHEEL,
    WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_XBUTTONDOWN,
};

use super::service::{WM_APP_DOUBLE_CTRL, WM_APP_FOLDER_MENU, WM_APP_WATCH_MOUSE};
use super::state::{CtrlDoubleShift, DoubleCtrl, KeyEvent, Modifiers, TypeCapture, Verdict};
use super::{window, InputConfig};
use crate::events::{PlatformEvent, TypeHost, TypeTarget};

/// Sends to the app without ever blocking the hook.
#[derive(Clone)]
pub(super) struct Outbox {
    pub sender: Sender<PlatformEvent>,
    pub wake: Arc<dyn Fn() + Send + Sync>,
}

impl Outbox {
    pub fn send(&self, event: PlatformEvent) -> bool {
        let sent = self.sender.try_send(event).is_ok();
        if sent {
            (self.wake)();
        }
        sent
    }
}

pub(super) struct HookState {
    pub double: DoubleCtrl,
    pub folder: CtrlDoubleShift,
    pub capture: TypeCapture,
    pub config: InputConfig,
    pub out: Outbox,
    /// Set by `Controller::end_capture`; read before the next key so no key races past it.
    pub end_requested: Arc<AtomicBool>,
    pub window: isize,
    /// `GetTickCount` value of the last keyboard event seen.
    pub last_event: u32,
    /// Last foreground window looked at and whether type-to-search may apply to it.
    pub host: Option<(isize, bool)>,
}

thread_local! {
    pub(super) static STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

/// Runs `f` on the hook state. `None` if there is none or it is in use further up the stack.
pub(super) fn with_state<R>(f: impl FnOnce(&mut HookState) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

pub(super) unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lparam points to a KBDLLHOOKSTRUCT valid for this call.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if with_state(|s| s.key(key, down)) == Some(true) {
            return LRESULT(1);
        }
    }
    // SAFETY: passing the unchanged arguments down the chain.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Installed only while a double tap is under way, so clicks and wheel zoom cancel it without
/// hooking the mouse the rest of the time.
pub(super) unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && matches!(
            wparam.0 as u32,
            WM_LBUTTONDOWN
                | WM_RBUTTONDOWN
                | WM_MBUTTONDOWN
                | WM_XBUTTONDOWN
                | WM_MOUSEWHEEL
                | WM_MOUSEHWHEEL
        )
    {
        with_state(|s| {
            s.double.cancel();
            s.folder.cancel();
        });
    }
    // SAFETY: passing the unchanged arguments down the chain.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Keys sent by programs are not typing. The live tests have nothing else, so with their feature only
/// the keys that Fynder itself sends count as injected.
fn is_injected(flag: bool, extra: usize) -> bool {
    flag && (!cfg!(feature = "live-input") || extra == super::OWN_INPUT)
}

fn down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: no preconditions.
    unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
}

fn modifiers() -> Modifiers {
    let ctrl = down(VK_CONTROL);
    Modifiers {
        ctrl,
        alt: down(VK_MENU),
        shift: down(VK_SHIFT),
        win: down(VK_LWIN) || down(VK_RWIN),
        altgr: ctrl && down(VK_RMENU),
    }
}

impl HookState {
    /// True if the key is to be swallowed.
    fn key(&mut self, k: &KBDLLHOOKSTRUCT, is_down: bool) -> bool {
        self.last_event = k.time;
        if self.end_requested.swap(false, Ordering::AcqRel) {
            self.capture.end();
        }
        let event = KeyEvent {
            vk: k.vkCode as u16,
            scan: k.scanCode as u16,
            down: is_down,
            injected: is_injected(k.flags.contains(LLKHF_INJECTED), k.dwExtraInfo),
            time_ms: k.time,
            mods: modifiers(),
        };

        // Both see every key.
        let double = self.config.double_ctrl && self.double.key(&event);
        let folder = self.config.folder_menu && self.folder.key(&event);
        let message = match (double, folder) {
            // Full-screen and exclusion checks are too slow for the hook.
            (true, _) => Some(WM_APP_DOUBLE_CTRL),
            (_, true) => Some(WM_APP_FOLDER_MENU),
            // Installs the mouse hook, or extends how long it stays.
            _ => (self.double.pending() || self.folder.pending()).then_some(WM_APP_WATCH_MOUSE),
        };
        if let Some(message) = message {
            // SAFETY: posting to our own window.
            let _ = unsafe { PostMessageW(Some(HWND(self.window as *mut _)), message, WPARAM(0), LPARAM(0)) };
        }

        if !self.config.type_to_search {
            return false;
        }
        // SAFETY: no preconditions.
        let foreground = unsafe { GetForegroundWindow() };
        let host = &mut self.host;
        let config = &self.config;
        let verdict = self.capture.key(
            &event,
            foreground.0 as isize,
            || classify(foreground, host, config),
            || translate(k, foreground, event.mods),
        );
        let message = match verdict {
            Verdict::Pass => return false,
            Verdict::Swallow => return true,
            Verdict::Start { text, target } => PlatformEvent::TypeStart { text, target },
            Verdict::More(text) => PlatformEvent::TypeMore { text },
            Verdict::Key(key) => PlatformEvent::TypeKey(key),
        };
        let delivered = self.out.send(message);
        if !delivered {
            self.capture.abort(event.vk);
        }
        delivered
    }
}

fn classify(foreground: HWND, cache: &mut Option<(isize, bool)>, config: &InputConfig) -> Option<TypeTarget> {
    let id = foreground.0 as isize;
    let allowed = match *cache {
        Some((hwnd, allowed)) if hwnd == id => allowed,
        _ => {
            let allowed = is_host_class(foreground) && !is_excluded(foreground, &config.excluded_apps);
            *cache = Some((id, allowed));
            allowed
        }
    };
    if !allowed {
        return None;
    }
    // The focus check is the cheap one and says no most often.
    crate::explorer::focus::classify_foreground().filter(|target| {
        let wanted = match target.host {
            TypeHost::Explorer => true,
            TypeHost::Desktop => config.desktop,
            TypeHost::FileDialog => config.dialogs,
        };
        wanted && !window::is_fullscreen_foreground()
    })
}

pub(super) fn class_name(hwnd: HWND, buffer: &mut [u16; 64]) -> &[u16] {
    // SAFETY: the buffer is passed with its length.
    let len = unsafe { GetClassNameW(hwnd, buffer) };
    &buffer[..usize::try_from(len).unwrap_or(0).min(buffer.len())]
}

pub(super) fn class_is(class: &[u16], name: &str) -> bool {
    class.iter().copied().eq(name.encode_utf16())
}

fn is_host_class(hwnd: HWND) -> bool {
    let mut buffer = [0; 64];
    let class = class_name(hwnd, &mut buffer);
    ["CabinetWClass", "ExploreWClass", "Progman", "WorkerW", "#32770"]
        .iter()
        .any(|name| class_is(class, name))
}

/// Whether the process that owns `hwnd` has one of the listed executable names.
pub(super) fn is_excluded(hwnd: HWND, excluded: &[String]) -> bool {
    if excluded.is_empty() {
        return false;
    }
    let mut pid = 0;
    // SAFETY: `pid` outlives the call.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    process_path(pid).is_some_and(|path| name_listed(&path, excluded))
}

/// The program file of a running process.
pub(super) fn process_path(pid: u32) -> Option<String> {
    // SAFETY: the handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: `len` holds the buffer size on entry and the used length on return.
    let queried = unsafe {
        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len)
    };
    // SAFETY: opened above, closed once.
    let _ = unsafe { CloseHandle(process) };
    queried.ok()?;
    Some(String::from_utf16_lossy(&path[..(len as usize).min(1024)]))
}

fn name_listed(path: &str, excluded: &[String]) -> bool {
    let name = path.rsplit('\\').next().unwrap_or(path).to_lowercase();
    excluded.iter().any(|e| e.to_lowercase() == name)
}

/// The text the key produces in the foreground window's layout. `None` for dead keys and keys with
/// no character.
fn translate(k: &KBDLLHOOKSTRUCT, foreground: HWND, mods: Modifiers) -> Option<String> {
    let mut keys = [0u8; 256];
    let mut set = |vk: VIRTUAL_KEY, bits: u8| keys[usize::from(vk.0) & 255] |= bits;
    if mods.shift {
        set(VK_SHIFT, 0x80);
    }
    if mods.altgr {
        set(VK_CONTROL, 0x80);
        set(VK_MENU, 0x80);
        set(VK_RMENU, 0x80);
    }
    // SAFETY: no preconditions. The first call refreshes this thread's copy of the key state.
    let caps = unsafe {
        GetKeyState(0);
        GetKeyState(i32::from(VK_CAPITAL.0)) & 1 != 0
    };
    if caps {
        set(VK_CAPITAL, 1);
    }
    let mut text = [0u16; 8];
    // SAFETY: all buffers are passed with their sizes. Flag 4 leaves the dead-key state alone.
    let len = unsafe {
        let layout = GetKeyboardLayout(GetWindowThreadProcessId(foreground, None));
        ToUnicodeEx(k.vkCode, k.scanCode, &keys, &mut text, 4, Some(layout))
    };
    let len = usize::try_from(len).ok().filter(|&n| n > 0)?;
    String::from_utf16(text.get(..len)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_from_programs_are_not_typing() {
        assert!(is_injected(true, crate::input::OWN_INPUT));
        assert!(!is_injected(false, 0));
        assert_eq!(is_injected(true, 0), !cfg!(feature = "live-input"));
    }

    #[test]
    fn exclusion_matches_file_name_only_ignoring_case() {
        let list = vec!["Game.EXE".to_string()];
        assert!(name_listed("C:\\Games\\game.exe", &list));
        assert!(!name_listed("C:\\game.exe\\other.exe", &list));
        assert!(!name_listed("C:\\Games\\mygame.exe", &list));
    }
}
