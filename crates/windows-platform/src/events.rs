//! Events from hooks, tray and other instances to the app. Sent over a channel; the sender side then
//! wakes the UI through the callback given to `input::start`.

/// Raw window handle value; `isize` keeps it `Send`.
pub type RawHwnd = isize;

/// Where the user started typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeHost {
    /// File list of an Explorer window.
    Explorer,
    Desktop,
    /// File list of a standard open/save dialog.
    FileDialog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypeTarget {
    pub host: TypeHost,
    /// Top-level window that owns the file list.
    pub top: RawHwnd,
    /// The focused file list window itself.
    pub list: RawHwnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrayCommand {
    /// Left click.
    Open,
    DeepSearch,
    PauseIndexing,
    ResumeIndexing,
    ToggleWidget,
    Settings,
    /// "Update now": the first entry of the menu, or a click on the message about it.
    Update,
    Exit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlatformEvent {
    /// Two clean Ctrl taps.
    DoubleCtrl,
    /// Ctrl held and Shift tapped twice.
    FolderMenu,
    /// A registered hotkey; the id is the one passed at registration.
    Hotkey(u32),
    /// Printable text typed into a file list. The key press was swallowed. Until
    /// `input::Controller::end_capture` further typing arrives as `TypeMore`, so nothing is lost
    /// while the search bar takes focus.
    TypeStart {
        text: String,
        target: TypeTarget,
    },
    TypeMore {
        text: String,
    },
    /// Backspace, Escape or Enter pressed while still capturing.
    TypeKey(CapturedKey),
    Tray(TrayCommand),
    /// Another process start was redirected here with these arguments.
    SecondInstance(Vec<String>),
    /// Settings changed in Windows: theme, accent, DPI, or displays.
    SystemChanged,
    /// A standard file dialog came to the foreground.
    FileDialogOpened {
        top: RawHwnd,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapturedKey {
    Backspace,
    Escape,
    Enter,
}
