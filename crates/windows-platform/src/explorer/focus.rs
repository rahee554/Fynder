//! Decides whether a key press belongs to a file list. Called from the keyboard hook.
use crate::events::TypeTarget;

/// The file list that has keyboard focus right now, or `None` for anything else: address bar, search
/// box, rename edit, navigation tree, any other program, or an IME composition in progress.
///
/// Runs inside a low-level hook: plain window queries only (`GetForegroundWindow`,
/// `GetGUIThreadInfo`, class names); no COM, no UI Automation, no cross-process messages, well under
/// 1 ms.
pub fn classify_foreground() -> Option<TypeTarget> {
    None
}
