//! Low-level input, hotkeys, tray, single instance and window helpers. Owner: SF-09.
//!
//! Call order for the app: [`instance::acquire`] first, then [`start`]. There is no mouse gesture
//! (double-click/middle-click menu); it is deliberately left out.

pub mod frame;
pub mod glass;
mod hook;
pub mod hotkey;
pub mod instance;
mod service;
pub mod state;
mod tray;
pub mod window;

pub use hotkey::{Hotkey, HotkeySpec};
pub use service::{on_end_session, start, Controller};
pub use tray::TrayStatus;

/// Marks the keys that Fynder sends itself (`dwExtraInfo`), so that they are never taken for typing.
pub(crate) const OWN_INPUT: usize = 0x4659_4E44;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputConfig {
    pub double_ctrl: bool,
    /// Longest pause between the two taps.
    pub double_ctrl_gap_ms: u32,
    /// Ctrl held and Shift tapped twice, with the same pause.
    pub folder_menu: bool,
    /// Typing in the file list of an Explorer window starts a search.
    pub type_to_search: bool,
    /// The same on the desktop.
    pub desktop: bool,
    /// The same in open and save dialogs.
    pub dialogs: bool,
    /// Executable names (`game.exe`, any case) for which all of these are off.
    pub excluded_apps: Vec<String>,
    pub tray_visible: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            double_ctrl: true,
            double_ctrl_gap_ms: 350,
            folder_menu: true,
            type_to_search: true,
            desktop: true,
            dialogs: true,
            excluded_apps: Vec::new(),
            tray_visible: true,
        }
    }
}

/// NUL-terminated UTF-16.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
