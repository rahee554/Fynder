//! Small stateless Windows queries used by the app: local time, drives, window placement and contrast
//! theme colours.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{FILETIME, HWND, SYSTEMTIME};
use windows::Win32::Globalization::{GetDateFormatEx, DATE_SHORTDATE, ENUM_DATE_FORMATS_FLAGS};
use windows::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT,
    SYS_COLOR_INDEX,
};
use windows::Win32::Storage::FileSystem::GetLogicalDrives;
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Videos,
    SHGetKnownFolderPath, KF_FLAG_DEFAULT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, SetWindowPos, SystemParametersInfoW, HWND_TOPMOST, SPI_GETHIGHCONTRAST, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use crate::events::RawHwnd;

const EPOCH_1601: i64 = 11_644_473_600;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

/// Memory of this process that no other process shares and that is in RAM now, the number Task Manager
/// shows. `None` before Windows 10 22H2, which does not report it.
pub fn private_working_set() -> Option<u64> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
    let size = std::mem::size_of_val(&counters) as u32;
    // SAFETY: the pointer is to a local whose size is passed; the pseudo handle needs no closing.
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            std::ptr::from_mut(&mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        )
    };
    // An older Windows fills the shorter structure and leaves the rest zero.
    Some(counters.PrivateWorkingSetSize as u64).filter(|&bytes| ok.as_bool() && bytes > 0)
}

/// Wall clock time of a Unix timestamp, with the daylight saving rules of that date.
pub fn local_time(unix: i64) -> Option<LocalTime> {
    let ticks = u64::try_from(unix.checked_add(EPOCH_1601)?).ok()?.checked_mul(10_000_000)?;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: all pointers are to locals; `None` selects the current time zone.
    unsafe {
        FileTimeToSystemTime(&file, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(LocalTime {
        year: local.wYear,
        month: local.wMonth,
        day: local.wDay,
        hour: local.wHour,
        minute: local.wMinute,
        second: local.wSecond,
    })
}

/// Offset of local time from UTC in seconds at `unix`.
pub fn utc_offset(unix: i64) -> i32 {
    let Some(l) = local_time(unix) else { return 0 };
    // Days since 1970-03-01 based civil calendar arithmetic (Howard Hinnant).
    let (y, m) =
        if l.month > 2 { (i64::from(l.year), l.month) } else { (i64::from(l.year) - 1, l.month + 12) };
    let days =
        365 * y + y / 4 - y / 100 + y / 400 + (153 * (i64::from(m) - 3) + 2) / 5 + i64::from(l.day) - 719_469;
    let local = days * 86_400 + i64::from(l.hour) * 3600 + i64::from(l.minute) * 60 + i64::from(l.second);
    i32::try_from(local - unix).unwrap_or(0)
}

/// The date in the user's own short format.
pub fn short_date(t: LocalTime) -> String {
    let time = SYSTEMTIME { wYear: t.year, wMonth: t.month, wDay: t.day, ..Default::default() };
    let mut buf = [0u16; 80];
    // SAFETY: the buffer's length is passed; null names select the user's locale and its format.
    let n = unsafe {
        GetDateFormatEx(
            PCWSTR::null(),
            ENUM_DATE_FORMATS_FLAGS(DATE_SHORTDATE.0),
            Some(&time),
            PCWSTR::null(),
            Some(&mut buf),
            PCWSTR::null(),
        )
    };
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}

/// Folders that Windows knows by id. Each one may have been moved or redirected (OneDrive, a share).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownFolder {
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    Profile,
    ProgramFiles,
    ProgramFilesX86,
    ProgramData,
}

/// The folder as Windows gives it now, or `None` when the API fails or the folder is empty.
pub fn known_folder(kind: KnownFolder) -> Option<String> {
    let id = match kind {
        KnownFolder::Desktop => &FOLDERID_Desktop,
        KnownFolder::Documents => &FOLDERID_Documents,
        KnownFolder::Downloads => &FOLDERID_Downloads,
        KnownFolder::Pictures => &FOLDERID_Pictures,
        KnownFolder::Music => &FOLDERID_Music,
        KnownFolder::Videos => &FOLDERID_Videos,
        KnownFolder::Profile => &FOLDERID_Profile,
        KnownFolder::ProgramFiles => &FOLDERID_ProgramFiles,
        KnownFolder::ProgramFilesX86 => &FOLDERID_ProgramFilesX86,
        KnownFolder::ProgramData => &FOLDERID_ProgramData,
    };
    // SAFETY: the returned string is owned by us and freed by `take_pwstr`.
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok()?;
    Some(crate::shell::take_pwstr(path)).filter(|p| !p.is_empty())
}

/// The folder behind the desktop, also when it was moved (OneDrive).
pub fn desktop_folder() -> Option<String> {
    known_folder(KnownFolder::Desktop)
}

/// The Windows folder, such as `C:\Windows`, from the Windows API and not from the environment.
pub fn windows_folder() -> Option<String> {
    let mut buf = [0u16; 260];
    // SAFETY: the buffer and its length are passed; the call writes at most the length given.
    let len = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// The drive that holds Windows, as a root such as `C:`. `None` when the API fails or the folder is
/// not on a drive letter.
pub fn system_drive() -> Option<String> {
    let path = windows_folder()?;
    match path.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => {
            Some(format!("{}:", char::from(*letter).to_ascii_uppercase()))
        }
        _ => None,
    }
}

/// Bit 0 is A:, bit 1 is B: and so on.
pub fn drive_mask() -> u32 {
    // SAFETY: no arguments.
    unsafe { GetLogicalDrives() }
}

/// Moves and sizes a topmost overlay in one step, without activating it. Physical pixels.
pub fn place_window(hwnd: RawHwnd, x: i32, y: i32, w: i32, h: i32) {
    let flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    // SAFETY: a stale handle makes the call fail, which is harmless.
    let _ = unsafe { SetWindowPos(HWND(hwnd as *mut _), Some(HWND_TOPMOST), x, y, w, h, flags) };
}

pub fn window_exists(hwnd: RawHwnd) -> bool {
    // SAFETY: accepts any value.
    unsafe { IsWindow(Some(HWND(hwnd as *mut _))) }.as_bool()
}

/// Colours of an active contrast theme as (red, green, blue).
pub struct Contrast {
    pub window: (u8, u8, u8),
    pub text: (u8, u8, u8),
    pub highlight: (u8, u8, u8),
    pub highlight_text: (u8, u8, u8),
    pub hotlight: (u8, u8, u8),
}

/// `None` unless a Windows contrast theme is on.
pub fn contrast_theme() -> Option<Contrast> {
    let size = std::mem::size_of::<HIGHCONTRASTW>() as u32;
    let mut info = HIGHCONTRASTW { cbSize: size, ..Default::default() };
    // SAFETY: the structure's size is set in it and passed.
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size,
            Some((&raw mut info).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()?;
    if !info.dwFlags.contains(HCF_HIGHCONTRASTON) {
        return None;
    }
    let color = |i: SYS_COLOR_INDEX| {
        // SAFETY: plain query.
        let c = unsafe { GetSysColor(i) };
        (c as u8, (c >> 8) as u8, (c >> 16) as u8)
    };
    Some(Contrast {
        window: color(COLOR_WINDOW),
        text: color(COLOR_WINDOWTEXT),
        highlight: color(COLOR_HIGHLIGHT),
        highlight_text: color(COLOR_HIGHLIGHTTEXT),
        hotlight: color(COLOR_HOTLIGHT),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_and_offset_agree() {
        for unix in [0, 951_782_400, 1_709_164_800, 1_798_000_000] {
            let offset = i64::from(utc_offset(unix));
            assert!(offset.abs() <= 14 * 3600 && offset % 900 == 0, "{offset}");
            let t = local_time(unix).expect("time");
            let seconds = (unix + offset).rem_euclid(86_400);
            assert_eq!(i64::from(t.hour) * 3600 + i64::from(t.minute) * 60 + i64::from(t.second), seconds);
        }
        assert_eq!(local_time(i64::MAX), None);
        assert_eq!(local_time(i64::MIN), None);
    }

    #[test]
    fn date_has_the_year() {
        let t = LocalTime { year: 2026, month: 12, day: 24, ..Default::default() };
        assert!(short_date(t).contains("26"), "{}", short_date(t));
    }

    #[test]
    fn folder_access() {
        assert_ne!(drive_mask(), 0);
    }

    #[test]
    fn system_drive_is_a_drive_that_exists() {
        let drive = system_drive().expect("the Windows folder is on a drive letter");
        assert!(matches!(drive.as_bytes(), [l, b':'] if l.is_ascii_uppercase()), "{drive}");
        assert_ne!(drive_mask() & (1 << (drive.as_bytes()[0] - b'A')), 0, "{drive} is a drive");
        if let Ok(env) = std::env::var("SystemDrive") {
            assert!(env.eq_ignore_ascii_case(&drive), "{env} and {drive}");
        }
    }

    #[test]
    fn known_folders_are_absolute_paths() {
        for kind in [KnownFolder::Downloads, KnownFolder::Documents, KnownFolder::Profile] {
            let path = known_folder(kind).unwrap_or_else(|| panic!("{kind:?} is known"));
            assert!(std::path::Path::new(&path).is_absolute(), "{kind:?}: {path}");
        }
    }
}
