//! Explorer windows, type-to-search targets and Quick Switch in file dialogs. Owner: SF-10.
//!
//! Compatibility (Windows 11 build 26300; Windows 10 22H2 is expected to match but was not run).
//! "live" = used on Windows Server 2025 by `scripts/test-live.ps1` and `live_tests.rs`, "unit" = tests
//! over class trees, "not verified" = no live evidence.
//!
//! | Case | Behaviour | Evidence |
//! |---|---|---|
//! | Explorer file list (`DirectUIHWND` in `SHELLDLL_DefView`) | typing target | live, unit |
//! | Explorer navigation tree, address bar, search box, XAML islands | ignored | live, unit |
//! | Rename edit in list or desktop | ignored | live (list), unit |
//! | Desktop icons (`Progman`/`WorkerW`, `SysListView32`) | typing target | live, unit |
//! | Open/save dialog file list | typing target | live, unit |
//! | Menu, move/size, legacy IME composition window | ignored | unit |
//! | TSF IME composition (Windows 10/11 CJK IMEs) | NOT detectable without messages | - |
//! | Folder, navigate, select, selected items, reveal | COM (`shell_windows`) | live |
//! | Several tabs in one window | COM (`shell_windows`) | not verified |
//! | Modern dialog: current folder, navigate, pick file | window messages, Ctrl+L | live |
//! | Current folder shown by name (Documents, This PC, libraries) | `None` | unit |
//! | Old-style `GetOpenFileName` dialogs | detected, navigation `Unsupported` | unit |
//! | Custom dialogs (no `SHELLDLL_DefView`), folder tree pickers | not detected | unit |
//! | Elevated Explorer or dialog, app not elevated | blocked by UIPI, returns an error | not verified |
//!
//! Dialogs are never confirmed: there is no file-name-field fallback, and Enter is only ever sent
//! straight to the address edit, which bypasses the dialog's default button.
pub mod dialogs;
pub mod focus;
pub mod paths;
mod pick;
mod service;
pub mod shell_windows;
mod window;

#[cfg(test)]
mod live_tests;

pub use service::{ExplorerError, ExplorerService, Result, Start};
pub use shell_windows::{ExplorerWindow, NavigateMethod};
