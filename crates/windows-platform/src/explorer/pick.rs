//! Marks a file in the list of an open or save dialog. The list belongs to another process and answers
//! only through UI Automation. Every call is bounded.
use super::paths;
use super::window::hwnd;
use crate::events::RawHwnd;
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;
use windows::core::{Interface, Result, BSTR, HSTRING};
use windows::Win32::Storage::FileSystem::{
    FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
    FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos, IShellItem, SHCreateItemFromParsingName, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
    SIGDN_NORMALDISPLAY,
};

/// The name under which Explorer lists a file: without its extension if that is how Windows is set.
pub fn shown_name(path: &str) -> Option<String> {
    // SAFETY: the string that comes back is copied and freed.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        text
    }
}

/// Whether `folder` is one of the user's own folders. The address bar shows only their name.
pub fn is_named_folder(folder: &str) -> bool {
    let known = [
        FOLDERID_Downloads,
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Pictures,
        FOLDERID_Music,
        FOLDERID_Videos,
    ];
    known.iter().any(|id| {
        // SAFETY: the string that comes back is copied and freed.
        unsafe {
            let Ok(path) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) else { return false };
            let text = path.to_string();
            CoTaskMemFree(Some(path.0.cast()));
            text.is_ok_and(|t| paths::same(&t, folder))
        }
    })
}

/// Whether something beside the file is listed under the same name: "Report" is `Report.pdf` and
/// `Report.docx` when extensions are not shown. A dialog may list only the wrong one of them.
fn has_double(parent: &str, leaf: &str, shown: &str, end: Instant) -> bool {
    let parent = parent.trim_end_matches('\\');
    let pattern = HSTRING::from(format!(r"{parent}\{shown}*"));
    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: `data` is what this level of information fills; the handle is closed once.
    unsafe {
        let Ok(find) = FindFirstFileExW(
            &pattern,
            FindExInfoBasic,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        ) else {
            return true;
        };
        let mut double;
        loop {
            let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
            let name = String::from_utf16_lossy(&data.cFileName[..len]);
            let other = !same_name(&name, leaf) && !matches!(name.as_str(), "." | "..");
            double = other && shown_name(&format!(r"{parent}\{name}")).is_none_or(|s| same_name(&s, shown))
                || Instant::now() >= end;
            if double || FindNextFileW(find, &mut data).is_err() {
                break;
            }
        }
        let _ = FindClose(find);
        double
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub struct Picker {
    automation: IUIAutomation2,
    name: VARIANT,
}

impl Picker {
    /// `None` also if the name in the list would not say for certain which file it is.
    pub fn new(path: &str, parent: &str, leaf: &str, end: Instant) -> Option<Self> {
        let shown = shown_name(path)?;
        if has_double(parent, leaf, &shown, end) {
            return None;
        }
        // SAFETY: COM is there for the length of a job of the service.
        unsafe {
            let automation: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            automation.SetConnectionTimeout(500).ok()?;
            automation.SetTransactionTimeout(500).ok()?;
            // Otherwise every selection waits up to two seconds for the focus. The list has it already, or
            // the user is typing in the name field.
            automation.SetAutoSetFocus(false).ok()?;
            Some(Self { automation, name: BSTR::from(shown.as_str()).into() })
        }
    }

    /// `view`: the window of the file list. False: it is not listed there (yet), or not for certain.
    pub fn mark(&self, view: RawHwnd) -> bool {
        self.try_mark(view).unwrap_or(false)
    }

    fn try_mark(&self, view: RawHwnd) -> Result<bool> {
        // SAFETY: COM calls on objects that live for this call.
        unsafe {
            let root = self.automation.ElementFromHandle(hwnd(view))?;
            let kind = VARIANT::from(UIA_ListControlTypeId.0);
            let is_list = self.automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &kind)?;
            let list = root.FindFirst(TreeScope_Subtree, &is_list)?;
            // The list only makes elements for the rows on the screen. This looks through all of them.
            let all: IUIAutomationItemContainerPattern =
                list.GetCurrentPattern(UIA_ItemContainerPatternId)?.cast()?;
            let item = all.FindItemByProperty(None, UIA_NamePropertyId, &self.name)?;
            // Only "there is no other" will do, not "no answer".
            match all.FindItemByProperty(&item, UIA_NamePropertyId, &self.name) {
                Err(none) if none.code().is_ok() => {}
                _ => return Ok(false),
            }
            if let Ok(far) = item
                .GetCurrentPattern(UIA_VirtualizedItemPatternId)
                .and_then(|p| p.cast::<IUIAutomationVirtualizedItemPattern>())
            {
                let _ = far.Realize();
            }
            let select: IUIAutomationSelectionItemPattern =
                item.GetCurrentPattern(UIA_SelectionItemPatternId)?.cast()?;
            select.Select()?;
            if let Ok(scroll) = item
                .GetCurrentPattern(UIA_ScrollItemPatternId)
                .and_then(|p| p.cast::<IUIAutomationScrollItemPattern>())
            {
                let _ = scroll.ScrollIntoView();
            }
            Ok(select.CurrentIsSelected()?.as_bool())
        }
    }
}

/// The name of the one marked item in the list, for tests.
#[cfg(test)]
pub fn marked(view: RawHwnd) -> Option<String> {
    // SAFETY: COM calls on objects that live for this call.
    unsafe {
        let automation: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        let root = automation.ElementFromHandle(hwnd(view)).ok()?;
        let on = automation
            .CreatePropertyCondition(UIA_SelectionItemIsSelectedPropertyId, &VARIANT::from(true))
            .ok()?;
        let all = root.FindAll(TreeScope_Subtree, &on).ok()?;
        (all.Length().ok()? == 1)
            .then(|| all.GetElement(0).ok()?.CurrentName().ok().map(|n| String::from_utf16_lossy(&n)))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_two_files_can_have() {
        // SAFETY: the thread of the test ends with it.
        let _ = unsafe { windows::Win32::System::Com::CoInitialize(None) };
        let dir = std::env::temp_dir().join(format!("fynder-double-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("folder");
        for name in ["report.pdf", "report.docx", "report 2.pdf", "alone.txt", "alone too.txt"] {
            std::fs::write(dir.join(name), "x").expect("file");
        }
        let parent = dir.to_string_lossy();
        let end = Instant::now() + Duration::from_secs(5);
        // As it is listed without extensions. What Windows shows for the others depends on its setting.
        let shown = |name: &str| shown_name(&format!(r"{parent}\{name}"));
        let docx = shown("report.docx").expect("name");
        let hidden = docx == "report";
        assert_eq!(has_double(&parent, "report.pdf", "report", end), hidden);
        assert!(!has_double(&parent, "alone.txt", "alone", end));
        assert!(!has_double(&parent, "report.pdf", "report.pdf", end));
        assert!(has_double(r"Z:\fynder-no-such-folder", "a", "a", end), "not certain");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
