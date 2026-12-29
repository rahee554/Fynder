//! The input thread: a hidden window that owns the hooks, hotkeys and tray icon.

use std::cell::{OnceCell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::OnceLock;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use windows::core::{w, Error, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, LASTINPUTINFO, MOD_ALT,
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
};
use windows::Win32::UI::Shell::{NINF_KEY, NIN_BALLOONUSERCLICK, NIN_SELECT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumChildWindows, GetForegroundWindow,
    GetMessageW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetTimer,
    SetWindowsHookExW, UnhookWindowsHookEx, UnregisterClassW, EVENT_SYSTEM_FOREGROUND, HHOOK, MSG,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_COPYDATA,
    WM_DISPLAYCHANGE, WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONUP, WM_QUERYENDSESSION, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_THEMECHANGED, WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::hook::{self, HookState, Outbox};
use super::state::{CtrlDoubleShift, DoubleCtrl, TypeCapture, MAX_TAP_MS};
use super::tray::{self, Messages, Tray, TrayStatus};
use super::{instance, window, HotkeySpec, InputConfig};
use crate::events::{PlatformEvent, TrayCommand};

const WM_APP_COMMAND: u32 = WM_APP + 1;
pub(super) const WM_APP_DOUBLE_CTRL: u32 = WM_APP + 2;
pub(super) const WM_APP_WATCH_MOUSE: u32 = WM_APP + 3;
const WM_APP_TRAY: u32 = WM_APP + 4;
pub(super) const WM_APP_FOLDER_MENU: u32 = WM_APP + 5;

const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

const TIMER_HEALTH: usize = 1;
const TIMER_MOUSE: usize = 2;
const TIMER_SYSTEM: usize = 3;
const TIMER_DIALOG: usize = 4;
const TIMER_TRAY: usize = 5;

const HEALTH_PERIOD_MS: u32 = 30_000;
/// How long a click on the tray icon waits for the newer message about the same click.
const TRAY_WAIT_MS: u32 = 300;
/// Least time between two re-installs triggered by foreground changes.
const REINSTALL_PAUSE_MS: u64 = 5_000;
const WTS_SESSION_UNLOCK_EVENT: usize = 8;

enum Command {
    Hotkeys(Vec<HotkeySpec>, Sender<Vec<Result<()>>>),
    Config(InputConfig),
    TrayVisible(bool),
    TrayStatus(String, TrayStatus),
    Notify(String, String),
    Update(Option<String>),
    NotifyUpdate(String, String),
    Shutdown,
}

/// Handle to the input thread. All methods are safe to call from any thread; do not call them from
/// inside the `wake` callback.
pub struct Controller {
    window: isize,
    commands: Sender<Command>,
    end_requested: Arc<AtomicBool>,
    thread: parking_lot::Mutex<Option<JoinHandle<()>>>,
}

impl Controller {
    /// The search bar has focus: stop swallowing typed keys. Takes effect before the next key.
    pub fn end_capture(&self) {
        self.end_requested.store(true, Ordering::Release);
    }

    /// Replaces all hotkeys. One result per entry, in order; `Err` means Windows or another program
    /// already has it.
    pub fn set_hotkeys(&self, hotkeys: &[HotkeySpec]) -> Vec<Result<()>> {
        let (reply, answer) = bounded(1);
        self.command(Command::Hotkeys(hotkeys.to_vec(), reply));
        answer
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or_else(|_| hotkeys.iter().map(|_| Err(E_FAIL.into())).collect())
    }

    pub fn set_config(&self, config: InputConfig) {
        self.command(Command::Config(config));
    }

    pub fn set_tray_visible(&self, visible: bool) {
        self.command(Command::TrayVisible(visible));
    }

    pub fn set_tray_status(&self, tooltip: &str, status: TrayStatus) {
        self.command(Command::TrayStatus(tooltip.into(), status));
    }

    pub fn notify(&self, title: &str, text: &str) {
        self.command(Command::Notify(title.into(), text.into()));
    }

    /// The first entry of the tray menu while an update is ready, `None` to remove it.
    pub fn set_tray_update(&self, label: Option<String>) {
        self.command(Command::Update(label));
    }

    /// The message about a ready update: a click on it is `TrayCommand::Update`.
    pub fn notify_update(&self, title: &str, text: &str) {
        self.command(Command::NotifyUpdate(title.into(), text.into()));
    }

    /// Removes hooks, hotkeys and icon and waits for the thread. Also done on drop.
    pub fn shutdown(&self) {
        let Some(thread) = self.thread.lock().take() else {
            return;
        };
        self.command(Command::Shutdown);
        if thread.thread().id() != std::thread::current().id() {
            let _ = thread.join();
        }
    }

    fn command(&self, command: Command) {
        if self.commands.send(command).is_ok() {
            // SAFETY: posting to a window of this process; fails harmlessly if it is gone.
            let _ = unsafe {
                PostMessageW(Some(HWND(self.window as *mut _)), WM_APP_COMMAND, WPARAM(0), LPARAM(0))
            };
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Starts the input thread. `wake` runs on that thread, sometimes inside the keyboard hook, after
/// an event was queued: it must only signal the UI loop. Use a bounded or unbounded channel with
/// room to spare; a full channel drops events (typed keys then pass through).
pub fn start(
    config: InputConfig,
    sender: Sender<PlatformEvent>,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<Controller> {
    let (commands, queue) = unbounded();
    let (ready, started) = bounded(1);
    let end_requested = Arc::new(AtomicBool::new(false));
    let flag = end_requested.clone();
    let out = Outbox { sender, wake: Arc::new(wake) };
    let thread = std::thread::Builder::new()
        .name("input".into())
        .spawn(move || run(config, out, flag, queue, ready))
        .map_err(|_| Error::from(E_FAIL))?;
    let window = started.recv().map_err(|_| Error::from(E_FAIL))??;
    Ok(Controller { window, commands, end_requested, thread: parking_lot::Mutex::new(Some(thread)) })
}

struct Service {
    window: isize,
    queue: Receiver<Command>,
    tray: Tray,
    /// Ids given by the app, indexed by the id registered with Windows.
    hotkeys: Vec<Option<u32>>,
    keyboard: Option<HHOOK>,
    mouse: Option<HHOOK>,
    taskbar_created: u32,
    reinstalled: Instant,
    /// Dialog being waited on and how many looks are left.
    dialog: Option<(isize, u8)>,
    /// A click that only came as a plain mouse message so far, and where it was.
    tray_click: Option<(u32, Option<(i32, i32)>)>,
}

type Job = Arc<dyn Fn() + Send + Sync>;

static END_SESSION: OnceLock<Job> = OnceLock::new();
const END_SESSION_LIMIT: Duration = Duration::from_secs(2);

/// `save` runs when Windows ends the session, before the answer to Windows; it gets two seconds. The
/// first call counts.
pub fn on_end_session(save: impl Fn() + Send + Sync + 'static) {
    let _ = END_SESSION.set(Arc::new(save));
}

/// Runs `job` on a thread of its own and waits for it, at most `limit`.
fn run_bounded(job: Job, limit: Duration) {
    let (done, finished) = bounded(1);
    let spawned = std::thread::Builder::new().name("end session".into()).spawn(move || {
        job();
        let _ = done.send(());
    });
    if spawned.is_ok() {
        let _ = finished.recv_timeout(limit);
    }
}

thread_local! {
    /// Apart from `SERVICE` so that events still get out while that is borrowed.
    static OUT: OnceCell<Outbox> = const { OnceCell::new() };
    // Borrowed only briefly: tray and menu calls pump messages and re-enter the window procedure.
    static SERVICE: RefCell<Option<Service>> = const { RefCell::new(None) };
}

fn with_service<R>(f: impl FnOnce(&mut Service) -> R) -> Option<R> {
    SERVICE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

fn run(
    config: InputConfig,
    out: Outbox,
    end_requested: Arc<AtomicBool>,
    queue: Receiver<Command>,
    ready: Sender<Result<isize>>,
) {
    // SAFETY: affect only this thread.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let (window, class, module) = match create_window() {
        Ok(created) => created,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };

    hook::STATE.with(|s| {
        *s.borrow_mut() = Some(HookState {
            double: DoubleCtrl::new(config.double_ctrl_gap_ms),
            folder: CtrlDoubleShift::new(config.double_ctrl_gap_ms),
            capture: TypeCapture::default(),
            config: config.clone(),
            out: out.clone(),
            end_requested,
            window: window.0 as isize,
            last_event: 0,
            host: None,
        });
    });
    let tray_visible = config.tray_visible;
    OUT.with(|o| {
        let _ = o.set(out);
    });
    SERVICE.with(|s| {
        *s.borrow_mut() = Some(Service {
            window: window.0 as isize,
            queue,
            tray: Tray::new(window, WM_APP_TRAY),
            hotkeys: Vec::new(),
            keyboard: None,
            mouse: None,
            // SAFETY: static string.
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            reinstalled: Instant::now(),
            dialog: None,
            tray_click: None,
        });
    });

    let keyboard = sync_keyboard_hook(false);
    with_service(|s| s.tray.set_visible(tray_visible));
    // SAFETY: the window belongs to this thread; the callback is a plain function.
    let events = unsafe {
        let _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
        SetTimer(Some(window), TIMER_HEALTH, HEALTH_PERIOD_MS, None);
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    if keyboard.is_err() {
        // SAFETY: makes the loop below exit at once, so everything is cleaned up.
        unsafe { PostQuitMessage(0) };
    }
    let _ = ready.send(keyboard.map(|()| window.0 as isize));

    let mut message = MSG::default();
    // SAFETY: standard message loop; `message` outlives each call.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }

    if let Some(service) = SERVICE.with(|s| s.borrow_mut().take()) {
        for hook in [service.keyboard, service.mouse].into_iter().flatten() {
            // SAFETY: installed by this thread, removed once.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
        unregister_hotkeys(window, &service.hotkeys);
        drop(service.tray);
    }
    hook::STATE.with(|s| s.borrow_mut().take());
    // SAFETY: everything released here was created above on this thread.
    unsafe {
        if !events.is_invalid() {
            let _ = UnhookWinEvent(events);
        }
        let _ = WTSUnRegisterSessionNotification(window);
        let _ = DestroyWindow(window);
        let _ = UnregisterClassW(PCWSTR(class.as_ptr()), Some(module));
    }
}

fn create_window() -> Result<(HWND, Vec<u16>, HINSTANCE)> {
    let class = super::wide(&instance::window_class()?);
    // SAFETY: the class name outlives the class; the window procedure is a plain function. A
    // top-level window (not message-only) is needed to receive broadcasts.
    unsafe {
        let module: HINSTANCE = GetModuleHandleW(None)?.into();
        let registration = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassW(&registration) == 0 {
            return Err(Error::from_thread());
        }
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(class.as_ptr()),
            w!("Fynder"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module),
            None,
        )?;
        Ok((window, class, module))
    }
}

/// Installs, replaces or removes the keyboard hook to match the configuration. It is not installed
/// at all while the features that need it are off.
fn sync_keyboard_hook(reinstall: bool) -> Result<()> {
    let wanted =
        hook::with_state(|s| s.config.double_ctrl || s.config.folder_menu || s.config.type_to_search);
    let Some(wanted) = wanted else {
        return Ok(());
    };
    with_service(|s| {
        if wanted && !reinstall && s.keyboard.is_some() {
            return Ok(());
        }
        let old = s.keyboard.take();
        let mut result = Ok(());
        if wanted {
            // SAFETY: the procedure is a plain function; this thread pumps messages. The new hook
            // goes in before the old one comes out, and nothing is dispatched in between.
            match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook::keyboard_proc), None, 0) } {
                Ok(new) => s.keyboard = Some(new),
                Err(error) => result = Err(error),
            }
            s.reinstalled = Instant::now();
        }
        if let Some(old) = old {
            // SAFETY: installed by us. Fails harmlessly if Windows already dropped it.
            let _ = unsafe { UnhookWindowsHookEx(old) };
        }
        result
    })
    .unwrap_or(Ok(()))
}

/// Windows removes a slow hook without saying so. If there was input after the last key we saw,
/// put a fresh one in (mouse input counts too; re-installing is cheap).
fn check_hook_health(min_pause_ms: u64) {
    let Some(seen) = hook::with_state(|s| s.last_event) else {
        return;
    };
    let mut input = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `input` is sized as required.
    if !unsafe { GetLastInputInfo(&mut input) }.as_bool() {
        return;
    }
    let due = with_service(|s| {
        s.keyboard.is_some() && s.reinstalled.elapsed() >= Duration::from_millis(min_pause_ms)
    });
    let missed = input.dwTime.wrapping_sub(seen) as i32 > 1000;
    if due == Some(true) && missed {
        let _ = sync_keyboard_hook(true);
    }
}

fn unregister_hotkeys(window: HWND, hotkeys: &[Option<u32>]) {
    for (native, _) in hotkeys.iter().enumerate().filter(|(_, id)| id.is_some()) {
        // SAFETY: registered by this thread for this window.
        let _ = unsafe { UnregisterHotKey(Some(window), native as i32) };
    }
}

fn register_hotkeys(window: HWND, specs: &[HotkeySpec]) -> Vec<Result<()>> {
    with_service(|s| {
        unregister_hotkeys(window, &s.hotkeys);
        s.hotkeys.clear();
        specs
            .iter()
            .enumerate()
            .map(|(native, spec)| {
                let key = spec.hotkey;
                let mut modifiers = MOD_NOREPEAT;
                for (on, flag) in
                    [(key.ctrl, MOD_CONTROL), (key.alt, MOD_ALT), (key.shift, MOD_SHIFT), (key.win, MOD_WIN)]
                {
                    if on {
                        modifiers |= HOT_KEY_MODIFIERS(flag.0);
                    }
                }
                let result = if native > 0xBFFF || key.vk == 0 {
                    Err(E_INVALIDARG.into())
                } else {
                    // SAFETY: the window is ours and the id is in the application range.
                    unsafe { RegisterHotKey(Some(window), native as i32, modifiers, u32::from(key.vk)) }
                };
                s.hotkeys.push(result.is_ok().then_some(spec.id));
                result
            })
            .collect()
    })
    .unwrap_or_else(|| specs.iter().map(|_| Err(E_FAIL.into())).collect())
}

fn run_commands(window: HWND) {
    loop {
        let Some(Some(command)) = with_service(|s| s.queue.try_recv().ok()) else {
            return;
        };
        match command {
            Command::Hotkeys(specs, reply) => {
                let _ = reply.send(register_hotkeys(window, &specs));
            }
            Command::Config(config) => {
                let visible = config.tray_visible;
                hook::with_state(|s| {
                    s.double = DoubleCtrl::new(config.double_ctrl_gap_ms);
                    s.folder = CtrlDoubleShift::new(config.double_ctrl_gap_ms);
                    if !config.type_to_search {
                        s.capture.reset();
                    }
                    s.host = None;
                    s.config = config;
                });
                if let Err(_error) = sync_keyboard_hook(false) {
                    with_service(|s| {
                        s.tray.notify("Fynder", "Keyboard shortcuts could not be enabled.", false);
                    });
                }
                with_service(|s| {
                    if s.tray.visible != visible {
                        s.tray.set_visible(visible);
                    }
                });
            }
            Command::TrayVisible(visible) => {
                with_service(|s| s.tray.set_visible(visible));
            }
            Command::TrayStatus(tooltip, status) => {
                with_service(|s| s.tray.set_status(tooltip, status));
            }
            Command::Notify(title, text) => {
                with_service(|s| s.tray.notify(&title, &text, false));
            }
            Command::Update(label) => {
                with_service(|s| s.tray.update = label);
            }
            Command::NotifyUpdate(title, text) => {
                with_service(|s| s.tray.notify(&title, &text, true));
            }
            Command::Shutdown => {
                // SAFETY: ends this thread's loop.
                unsafe { PostQuitMessage(0) };
                return;
            }
        }
    }
}

fn emit(event: PlatformEvent) {
    OUT.with(|out| {
        if let Some(out) = out.get() {
            out.send(event);
        }
    });
}

/// Double Ctrl, or the keys of the folder menu.
fn taps(event: PlatformEvent) {
    let excluded = hook::with_state(|s| s.config.excluded_apps.clone()).unwrap_or_default();
    // SAFETY: no preconditions.
    let foreground = unsafe { GetForegroundWindow() };
    if !window::is_fullscreen_foreground() && !hook::is_excluded(foreground, &excluded) {
        emit(event);
    }
}

fn watch_mouse(window: HWND) {
    with_service(|s| {
        if s.mouse.is_none() {
            // SAFETY: plain function; this thread pumps messages.
            s.mouse = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(hook::mouse_proc), None, 0) }.ok();
        }
    });
    // The longest a sequence can go without another Ctrl or Shift event, which would restart this timer.
    let gap = hook::with_state(|s| s.double.gap_ms).unwrap_or(0);
    // SAFETY: our window.
    unsafe { SetTimer(Some(window), TIMER_MOUSE, gap.saturating_add(MAX_TAP_MS + 50), None) };
}

fn unwatch_mouse(window: HWND) {
    // SAFETY: our window.
    let _ = unsafe { KillTimer(Some(window), TIMER_MOUSE) };
    // Whatever was half done is too old now.
    hook::with_state(|s| {
        s.double.cancel();
        s.folder.expire();
    });
    if let Some(Some(mouse)) = with_service(|s| s.mouse.take()) {
        // SAFETY: installed by us, removed once.
        let _ = unsafe { UnhookWindowsHookEx(mouse) };
    }
}

unsafe extern "system" fn find_shell_view(child: HWND, found: LPARAM) -> BOOL {
    let mut buffer = [0; 64];
    if hook::class_is(hook::class_name(child, &mut buffer), "SHELLDLL_DefView") {
        // SAFETY: `found` is the address of a bool that outlives the enumeration.
        unsafe { *(found.0 as *mut bool) = true };
        return false.into();
    }
    true.into()
}

/// Reports `FileDialogOpened` once the dialog is seen to hold a shell view. The view can appear
/// after the dialog does, so this looks a few times.
fn check_dialog(window: HWND) {
    // SAFETY: our window.
    let _ = unsafe { KillTimer(Some(window), TIMER_DIALOG) };
    let Some(Some((dialog, looks))) = with_service(|s| s.dialog) else {
        return;
    };
    let mut found = false;
    // SAFETY: the callback only writes to `found`, during this call.
    unsafe {
        let _ = EnumChildWindows(
            Some(HWND(dialog as *mut _)),
            Some(find_shell_view),
            LPARAM(&mut found as *mut bool as isize),
        );
    }
    let again = !found && looks > 1;
    with_service(|s| s.dialog = again.then(|| (dialog, looks - 1)));
    if found {
        emit(PlatformEvent::FileDialogOpened { top: dialog });
    } else if again {
        // SAFETY: our window.
        unsafe { SetTimer(Some(window), TIMER_DIALOG, 200, None) };
    }
}

unsafe extern "system" fn foreground_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    foreground: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let id = foreground.0 as isize;
    // A queued event can be older than a capture, so ask what is in front now.
    // SAFETY: no preconditions.
    let current = unsafe { GetForegroundWindow() }.0 as isize;
    hook::with_state(|s| {
        if current != 0 {
            s.capture.foreground_changed(current);
        }
        s.double.cancel();
        s.folder.expire();
        s.host = None;
    });
    check_hook_health(REINSTALL_PAUSE_MS);
    let mut buffer = [0; 64];
    let is_dialog = hook::class_is(hook::class_name(foreground, &mut buffer), "#32770");
    with_service(|s| s.dialog = is_dialog.then_some((id, 5)));
    if let (true, Some(window)) = (is_dialog, with_service(|s| s.window)) {
        check_dialog(HWND(window as *mut _));
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_APP_COMMAND => run_commands(window),
        WM_APP_DOUBLE_CTRL => taps(PlatformEvent::DoubleCtrl),
        WM_APP_FOLDER_MENU => taps(PlatformEvent::FolderMenu),
        WM_APP_WATCH_MOUSE => watch_mouse(window),
        WM_APP_TRAY => tray_message(window, wparam, lparam),
        WM_HOTKEY => {
            let id = with_service(|s| s.hotkeys.get(wparam.0).copied().flatten());
            if let Some(Some(id)) = id {
                emit(PlatformEvent::Hotkey(id));
            }
        }
        WM_TIMER => match wparam.0 {
            TIMER_HEALTH => check_hook_health(u64::from(HEALTH_PERIOD_MS)),
            TIMER_MOUSE => unwatch_mouse(window),
            TIMER_DIALOG => check_dialog(window),
            TIMER_TRAY => tray_wait_over(window),
            TIMER_SYSTEM => {
                // SAFETY: our window.
                let _ = unsafe { KillTimer(Some(window), TIMER_SYSTEM) };
                with_service(|s| s.tray.update());
                emit(PlatformEvent::SystemChanged);
            }
            _ => {}
        },
        // These arrive in bursts; report once when they settle.
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_THEMECHANGED => {
            // SAFETY: our window.
            unsafe { SetTimer(Some(window), TIMER_SYSTEM, 250, None) };
        }
        WM_WTSSESSION_CHANGE if wparam.0 == WTS_SESSION_UNLOCK_EVENT => {
            hook::with_state(|s| {
                s.double.reset();
                s.folder.cancel();
                s.capture.reset();
                s.host = None;
            });
            let _ = sync_keyboard_hook(true);
        }
        WM_COPYDATA => {
            // SAFETY: for WM_COPYDATA the system passes a COPYDATASTRUCT valid for this call.
            let data = unsafe { (lparam.0 as *const COPYDATASTRUCT).as_ref() };
            let sender = HWND(wparam.0 as *mut _);
            // SAFETY: `data` came from the system as above.
            let args = data.and_then(|d| unsafe { instance::receive(sender, d) });
            let Some(args) = args else {
                return LRESULT(0);
            };
            emit(PlatformEvent::SecondInstance(args));
            return LRESULT(1);
        }
        WM_QUERYENDSESSION => return LRESULT(1),
        // Sign-out, or an installer that asks through the Restart Manager.
        WM_ENDSESSION if wparam.0 == 0 => {}
        WM_ENDSESSION | WM_CLOSE => {
            // Windows may end the process as soon as this returns, so what must be kept is written
            // here. The quit that is queued below does the same again if there is still time.
            if message == WM_ENDSESSION {
                if let Some(save) = END_SESSION.get() {
                    run_bounded(save.clone(), END_SESSION_LIMIT);
                }
            }
            emit(PlatformEvent::Tray(TrayCommand::Exit));
        }
        _ => {
            if with_service(|s| s.taskbar_created) == Some(message) {
                with_service(|s| {
                    if s.tray.visible {
                        s.tray.set_visible(true);
                    }
                });
            }
            // SAFETY: default handling with the unchanged arguments.
            return unsafe { DefWindowProcW(window, message, wparam, lparam) };
        }
    }
    LRESULT(0)
}

fn tray_message(window: HWND, wparam: WPARAM, lparam: LPARAM) {
    let message = (lparam.0 & 0xFFFF) as u32;
    match message {
        NIN_SELECT | NIN_KEYSELECT | WM_CONTEXTMENU => {
            // SAFETY: our window.
            let _ = unsafe { KillTimer(Some(window), TIMER_TRAY) };
            with_service(|s| {
                s.tray.messages = Messages::Version4;
                s.tray_click = None;
            });
            // The older version 3 sends the same messages, but the icon's id in place of the position.
            let at = if (lparam.0 >> 16) as u16 == tray::ICON_ID as u16 {
                Some((i32::from(wparam.0 as u16 as i16), i32::from((wparam.0 >> 16) as u16 as i16)))
            } else {
                window::cursor()
            };
            tray_click(window, message == WM_CONTEXTMENU, at);
        }
        WM_LBUTTONUP | WM_RBUTTONUP => match with_service(|s| s.tray.messages) {
            Some(Messages::Plain) => tray_click(window, message == WM_RBUTTONUP, window::cursor()),
            Some(Messages::Promised) => {
                with_service(|s| s.tray_click = Some((message, window::cursor())));
                // SAFETY: our window.
                unsafe { SetTimer(Some(window), TIMER_TRAY, TRAY_WAIT_MS, None) };
            }
            _ => {}
        },
        NIN_BALLOONUSERCLICK => {
            let update = with_service(|s| std::mem::take(&mut s.tray.update_told) && s.tray.update.is_some());
            if update == Some(true) {
                emit(PlatformEvent::Tray(TrayCommand::Update));
            }
        }
        _ => {}
    }
}

/// No newer message followed the click, so this taskbar sends plain ones only.
fn tray_wait_over(window: HWND) {
    // SAFETY: our window.
    let _ = unsafe { KillTimer(Some(window), TIMER_TRAY) };
    let click = with_service(|s| {
        let click = s.tray_click.take()?;
        s.tray.messages = Messages::Plain;
        Some(click)
    });
    if let Some(Some((message, at))) = click {
        tray_click(window, message == WM_RBUTTONUP, at);
    }
}

fn tray_click(window: HWND, menu: bool, at: Option<(i32, i32)>) {
    if !menu {
        return emit(PlatformEvent::Tray(TrayCommand::Open));
    }
    let (Some((x, y)), Some(status)) = (at, with_service(|s| s.tray.status)) else { return };
    let update = with_service(|s| s.tray.update.clone()).flatten();
    if let Some(command) = tray::show_menu(window, x, y, status, update.as_deref()) {
        emit(PlatformEvent::Tray(command));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::PlatformEvent;

    /// Manual, on a desktop you may type on:
    /// `cargo test -p windows-platform -- --ignored --nocapture manual_input`
    /// For 60 s: tap Ctrl twice (prints DoubleCtrl; not after Ctrl+C, Ctrl+click or AltGr); hold Ctrl
    /// and tap Shift twice (FolderMenu; not after Ctrl+Shift+T or Ctrl+Shift+Arrow); type in
    /// an Explorer file list (TypeStart, then TypeMore; the list must not react, and after 1.5 s
    /// keys go to Explorer again; needs SF-10); press Ctrl+Alt+F12 (Hotkey(7)); use the tray icon
    /// and its menu; restart Explorer (icon returns); open a Save dialog (FileDialogOpened);
    /// change the theme (SystemChanged, icon recolours); lock and unlock, then repeat double Ctrl.
    #[test]
    #[ignore = "installs global hooks and a tray icon"]
    fn manual_input() {
        let (sender, receiver) = unbounded::<PlatformEvent>();
        let controller = start(InputConfig::default(), sender, || {}).expect("start");
        let results =
            controller.set_hotkeys(&[HotkeySpec { id: 7, hotkey: "Ctrl+Alt+F12".parse().expect("hotkey") }]);
        println!("hotkeys: {results:?}");
        controller.notify("Fynder", "Manual input test running");
        let end = std::time::Instant::now() + Duration::from_secs(60);
        while let Ok(event) = receiver.recv_deadline(end) {
            println!("{event:?}");
            if event == PlatformEvent::Tray(TrayCommand::Exit) {
                break;
            }
        }
        controller.shutdown();
    }
}

#[cfg(test)]
mod end_session_tests {
    use super::*;

    #[test]
    fn the_end_of_the_session_waits_for_a_save_but_not_for_long() {
        let saved = Arc::new(AtomicBool::new(false));
        let flag = saved.clone();
        let job: Job = Arc::new(move || {
            std::thread::sleep(Duration::from_millis(50));
            flag.store(true, Ordering::SeqCst);
        });
        run_bounded(job, Duration::from_secs(5));
        assert!(saved.load(Ordering::SeqCst));
        let stuck: Job = Arc::new(|| std::thread::sleep(Duration::from_secs(30)));
        let started = Instant::now();
        run_bounded(stuck, Duration::from_millis(100));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
