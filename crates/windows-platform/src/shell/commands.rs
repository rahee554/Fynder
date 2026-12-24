//! System commands. Each runs one documented API or a system program with fixed arguments.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Registry::{
    RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{
    SHChangeNotify, SHEmptyRecycleBinW, SHQueryRecycleBinW, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
    SHQUERYRBINFO,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use super::actions::ActionError;
use super::{from_wide, hwnd, wide, ComGuard};

// Declared here: the crate does not enable the Shutdown and Power features of `windows`.
#[link(name = "user32")]
extern "system" {
    fn LockWorkStation() -> BOOL;
}
#[link(name = "powrprof")]
extern "system" {
    fn SetSuspendState(hibernate: u8, force: u8, wake_events_disabled: u8) -> u8;
}

fn last_error() -> ActionError {
    ActionError::Windows(windows::core::Error::from_thread())
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
}

/// System32 as Windows reports it. `%SystemRoot%` is set by whoever started us.
pub(crate) fn system_dir() -> PathBuf {
    let mut buf = [0u16; 260];
    // SAFETY: the size passed is the size of the buffer.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return PathBuf::from(r"C:\Windows\System32");
    }
    from_wide(&buf).into()
}

pub fn lock() -> Result<(), ActionError> {
    // SAFETY: no arguments.
    if unsafe { LockWorkStation() }.as_bool() {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// SetSuspendState needs the shutdown privilege switched on; users hold it but disabled.
fn enable_shutdown_privilege() -> windows::core::Result<()> {
    let name = wide("SeShutdownPrivilege");
    let mut token = HANDLE::default();
    let mut luid = LUID::default();
    // SAFETY: the token is closed on every path; structures match the declared sizes.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token)?;
        let result = LookupPrivilegeValueW(None, PCWSTR(name.as_ptr()), &mut luid).and_then(|()| {
            let state = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            AdjustTokenPrivileges(token, false, Some(&state), 0, None, None)
        });
        let _ = CloseHandle(token);
        result
    }
}

pub fn sleep() -> Result<(), ActionError> {
    enable_shutdown_privilege()?;
    // SAFETY: plain flags: suspend (not hibernate), not forced, wake events stay on.
    if unsafe { SetSuspendState(0, 0, 0) } != 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

#[derive(Clone, Copy)]
enum Power {
    Shutdown,
    Restart,
    SignOut,
}

fn shutdown_args(what: Power) -> &'static [&'static str] {
    match what {
        Power::Shutdown => &["/s", "/t", "0"],
        Power::Restart => &["/r", "/t", "0"],
        Power::SignOut => &["/l"],
    }
}

fn run_shutdown(what: Power) -> Result<(), ActionError> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = std::process::Command::new(system_dir().join("shutdown.exe"))
        .args(shutdown_args(what))
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(ActionError::Refused(format!("shutdown.exe failed: {status}")))
    }
}

/// The app must confirm first, also for `restart` and `sign_out`.
pub fn shutdown() -> Result<(), ActionError> {
    run_shutdown(Power::Shutdown)
}

pub fn restart() -> Result<(), ActionError> {
    run_shutdown(Power::Restart)
}

pub fn sign_out() -> Result<(), ActionError> {
    run_shutdown(Power::SignOut)
}

/// Windows asks for confirmation itself.
pub fn empty_recycle_bin(owner_hwnd: isize) -> Result<(), ActionError> {
    let _com = ComGuard::new();
    let mut info =
        SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    // SAFETY: info has its size set; no root means all drives. An empty bin makes emptying fail.
    unsafe {
        if SHQueryRecycleBinW(PCWSTR::null(), &mut info).is_ok() && info.i64NumItems == 0 {
            return Ok(());
        }
        SHEmptyRecycleBinW(hwnd(owner_hwnd), PCWSTR::null(), 0)?;
    }
    Ok(())
}

fn open_fixed(file: &str, params: &str) -> Result<(), ActionError> {
    let _com = ComGuard::new();
    let (file, params) = (wide(file), wide(params));
    // SAFETY: NUL terminated strings.
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize > 32 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// System programs the launcher's own commands start, from System32 with fixed arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemProgram {
    Cmd,
    PowerShell,
    TaskManager,
    /// The editor for the user's environment variables.
    Environment,
    /// Notepad with the hosts file. Saving needs administrator rights.
    Hosts,
}

/// `dir` is where a console starts. `admin` shows the Windows prompt.
pub fn start(program: SystemProgram, dir: Option<&Path>, admin: bool) -> Result<(), ActionError> {
    let _com = ComGuard::new();
    let system = system_dir();
    let (file, params) = match program {
        SystemProgram::Cmd => (system.join("cmd.exe"), String::new()),
        SystemProgram::PowerShell => (system.join(r"WindowsPowerShell\v1.0\powershell.exe"), String::new()),
        SystemProgram::TaskManager => (system.join("taskmgr.exe"), String::new()),
        SystemProgram::Environment => {
            (system.join("rundll32.exe"), "sysdm.cpl,EditEnvironmentVariables".to_string())
        }
        SystemProgram::Hosts => {
            (system.join("notepad.exe"), format!("\"{}\"", system.join(r"drivers\etc\hosts").display()))
        }
    };
    let (file, params) = (wide(file), wide(params));
    let dir = wide(dir.map_or(system, Path::to_path_buf));
    let verb = wide(if admin { "runas" } else { "open" });
    // SAFETY: NUL terminated strings that outlive the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR(dir.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize > 32 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// Opens a web address in the default browser. Anything but http and https is refused.
pub fn open_url(url: &str) -> Result<(), ActionError> {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    let web = lower.starts_with("https://") || lower.starts_with("http://");
    if !web || url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '"') {
        return Err(ActionError::Refused("not a web address".into()));
    }
    open_fixed(url, "")
}

/// Pages that can be opened, as the part after `ms-settings:`.
pub const SETTINGS_PAGES: &[&str] = &[
    "",
    "about",
    "appsfeatures",
    "appsforwebsites",
    "autoplay",
    "batterysaver",
    "bluetooth",
    "clipboard",
    "colors",
    "dateandtime",
    "defaultapps",
    "developers",
    "display",
    "easeofaccess",
    "mousetouchpad",
    "network-status",
    "network-wifi",
    "network-vpn",
    "nightlight",
    "notifications",
    "personalization",
    "personalization-background",
    "powersleep",
    "printers",
    "privacy",
    "regionlanguage",
    "signinoptions",
    "sound",
    "startupapps",
    "storagesense",
    "taskbar",
    "themes",
    "windowsupdate",
];

pub fn open_settings(page: &str) -> Result<(), ActionError> {
    if !SETTINGS_PAGES.contains(&page) {
        return Err(ActionError::Refused(format!("unknown settings page: {page}")));
    }
    open_fixed(&format!("ms-settings:{page}"), "")
}

/// Title and `control.exe` arguments.
pub const CONTROL_PANEL_ITEMS: &[(&str, &str)] = &[
    ("Control Panel", ""),
    ("Programs and Features", "appwiz.cpl"),
    ("Network Connections", "ncpa.cpl"),
    ("System Properties", "sysdm.cpl"),
    ("Sound", "mmsys.cpl"),
    ("Power Options", "powercfg.cpl"),
    ("Mouse", "main.cpl"),
    ("Date and Time", "timedate.cpl"),
    ("Internet Options", "inetcpl.cpl"),
    ("Firewall", "firewall.cpl"),
    ("User Accounts", "/name Microsoft.UserAccounts"),
    ("Devices and Printers", "/name Microsoft.DevicesAndPrinters"),
];

pub fn open_control_panel(title: &str) -> Result<(), ActionError> {
    let (_, args) = CONTROL_PANEL_ITEMS
        .iter()
        .find(|item| item.0 == title)
        .ok_or_else(|| ActionError::Refused(format!("unknown control panel item: {title}")))?;
    open_fixed(&system_dir().join("control.exe").to_string_lossy(), args)
}

const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";

/// Flips a value between `a` and `b` (anything else becomes `a`), tells Explorer, returns the new one.
fn flip(value: &str, a: u32, b: u32) -> Result<u32, ActionError> {
    let (key, value) = (wide(ADVANCED), wide(value));
    let mut current = 0u32;
    let mut size = 4u32;
    // SAFETY: current is 4 bytes as declared; strings are NUL terminated.
    unsafe {
        let read = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut current).cast()),
            Some(&mut size),
        );
        let next = next_value((read == ERROR_SUCCESS).then_some(current), a, b);
        let wrote = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            REG_DWORD.0,
            Some((&raw const next).cast()),
            4,
        );
        if wrote != ERROR_SUCCESS {
            return Err(ActionError::Windows(wrote.to_hresult().into()));
        }
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        Ok(next)
    }
}

fn next_value(current: Option<u32>, a: u32, b: u32) -> u32 {
    if current == Some(a) {
        b
    } else {
        a
    }
}

/// Returns true when hidden files are now shown.
pub fn toggle_hidden_files() -> Result<bool, ActionError> {
    // 1 = show, 2 = do not show.
    Ok(flip("Hidden", 1, 2)? == 1)
}

/// Returns true when file extensions are now shown.
pub fn toggle_extensions() -> Result<bool, ActionError> {
    Ok(flip("HideFileExt", 0, 1)? == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_open() {
        for bad in
            ["file:///C:/x", "ms-settings:about", "C:\\x.exe", "https://a b", "http://a\"b", "", "http"]
        {
            assert!(matches!(open_url(bad), Err(ActionError::Refused(_))), "{bad}");
        }
    }

    #[test]
    fn fixed_arguments_and_allow_lists() {
        assert_eq!(shutdown_args(Power::Shutdown), ["/s", "/t", "0"]);
        assert_eq!(shutdown_args(Power::Restart), ["/r", "/t", "0"]);
        assert_eq!(shutdown_args(Power::SignOut), ["/l"]);
        assert!(matches!(open_settings("x & calc"), Err(ActionError::Refused(_))));
        assert!(matches!(open_control_panel("nope"), Err(ActionError::Refused(_))));
        assert_eq!(next_value(Some(1), 1, 2), 2);
        assert_eq!(next_value(Some(2), 1, 2), 1);
        assert_eq!(next_value(None, 0, 1), 0);
    }

    /// Run one at a time by hand. Locks the session.
    #[test]
    #[ignore = "locks the workstation"]
    fn lock_session() {
        lock().expect("lock");
    }

    /// The PC must suspend and resume.
    #[test]
    #[ignore = "suspends the PC"]
    fn suspend() {
        sleep().expect("sleep");
    }

    /// Settings (Display), Control Panel (Sound) and the empty-bin confirmation must appear.
    #[test]
    #[ignore = "shows windows"]
    fn open_pages() {
        open_settings("display").expect("settings");
        open_control_panel("Sound").expect("control");
        empty_recycle_bin(0).expect("bin");
    }

    /// Explorer must show/hide hidden files and extensions; each is toggled twice to restore.
    #[test]
    #[ignore = "changes the registry"]
    fn toggles() {
        for _ in 0..2 {
            println!("hidden shown: {:?}", toggle_hidden_files());
            println!("extensions shown: {:?}", toggle_extensions());
        }
    }
}
