//! Dragging files out of our own windows into any program that takes files.
//!
//! The drop source is written against the raw vtable for the reason given in `recycle_sink`.
use std::cell::Cell;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};

use windows::core::{IUnknown, IUnknown_Vtbl, Interface, BOOL, GUID, HRESULT};
use windows::Win32::Foundation::{
    GlobalFree, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, E_NOINTERFACE, E_POINTER,
    POINT, S_OK,
};
use windows::Win32::System::Com::{
    IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{
    IDropSource, IDropSource_Vtbl, OleInitialize, OleUninitialize, DROPEFFECT, DROPEFFECT_COPY,
    DROPEFFECT_LINK, DROPEFFECT_MOVE,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{SHCreateDataObject, SHDoDragDrop};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetCursorPos, GetSystemMetrics, WindowFromPoint, GA_ROOT, SM_SWAPBUTTON,
};

use super::actions::drop_files;
use super::{hwnd, ComGuard, Pidl};
use crate::events::RawHwnd;
use crate::input::window;

type This = *mut c_void;

/// Items as the shell knows them.
pub struct Files {
    paths: Vec<PathBuf>,
    lists: Vec<Pidl>,
}

// SAFETY: item id lists are plain memory of the process-wide COM allocator, bound to no thread.
unsafe impl Send for Files {}

/// Looks the items up. What is gone is left out; `None` when nothing is left. Blocks: worker threads
/// only.
pub fn prepare<P: AsRef<Path>>(paths: &[P]) -> Option<Files> {
    let _com = ComGuard::new();
    let found = paths.iter().filter_map(|p| Some((p.as_ref().to_path_buf(), Pidl::parse(p.as_ref()).ok()?)));
    let (paths, lists): (Vec<_>, Vec<_>) = found.unzip();
    (!paths.is_empty()).then_some(Files { paths, lists })
}

/// Whether the main mouse button is held down now.
pub fn button_down() -> bool {
    // SAFETY: calls without pointers.
    unsafe {
        // This call sees the physical buttons, which left-handed users have swapped.
        let key = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        GetAsyncKeyState(key.0 as i32) < 0
    }
}

fn data_object(files: &Files) -> windows::core::Result<IDataObject> {
    let lists: Vec<*const ITEMIDLIST> = files.lists.iter().map(|p| p.0.cast_const()).collect();
    // SAFETY: the lists are absolute and outlive the call, which copies them.
    let data: IDataObject = unsafe { SHCreateDataObject(None, Some(&lists), None::<&IDataObject>)? };
    let format = file_list();
    // SAFETY: plain COM calls. The block is as large as what is copied into it. After a successful SetData
    // it belongs to the data object, else it is freed here.
    unsafe {
        // S_FALSE also means no. For items of several folders the shell leaves the list out that most programs ask for.
        if data.QueryGetData(&format) != S_OK {
            let bytes = drop_files(&files.paths);
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
            let to = GlobalLock(block);
            if to.is_null() {
                let _ = GlobalFree(Some(block));
                return Err(windows::core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast(), bytes.len());
            // Returns an error with code 0 when the lock count reaches zero.
            let _ = GlobalUnlock(block);
            let medium = STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: block },
                pUnkForRelease: ManuallyDrop::new(None),
            };
            if let Err(e) = data.SetData(&format, &medium, true) {
                let _ = GlobalFree(Some(block));
                return Err(e);
            }
        }
    }
    Ok(data)
}

/// CF_HDROP in global memory.
fn file_list() -> FORMATETC {
    FORMATETC {
        cfFormat: 15,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// Lets the user drag `files` with the button that is held now. Returns when they are dropped or the
/// drag is given up; true if they were let go outside of `owner`. To be called on the thread of `owner`;
/// its messages are handled meanwhile. `hide`: `owner` is cloaked once the mouse has left it, so that it is
/// not in the way; the caller shows it again.
pub fn run(files: &Files, owner: RawHwnd, hide: bool) -> windows::core::Result<bool> {
    // SAFETY: balanced below; the source outlives the call, as this function holds a reference to it.
    unsafe {
        OleInitialize(None)?;
        let result = data_object(files).and_then(|data| {
            let source = Source {
                vtbl: &VTABLE,
                references: Cell::new(1),
                owner,
                hide: Cell::new(hide),
                dropped: Cell::new(false),
            };
            let source = Box::into_raw(Box::new(source));
            let interface = IDropSource::from_raw(source.cast());
            let effects = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
            // What the target did does not matter: moving is always done by the target itself.
            let done = SHDoDragDrop(hwnd(owner), &data, &interface, effects);
            done.map(|_| (*source).dropped.get())
        });
        OleUninitialize();
        result
    }
}

#[repr(C)]
struct Source {
    vtbl: *const IDropSource_Vtbl,
    /// Only the thread of the drag uses it.
    references: Cell<u32>,
    owner: RawHwnd,
    hide: Cell<bool>,
    dropped: Cell<bool>,
}

impl Source {
    /// Asks for the window under the mouse, not for the place of `owner`: something else may lie over it,
    /// and once it is cloaked Windows looks through it.
    fn mouse_is_outside(&self) -> bool {
        let mut at = POINT::default();
        // SAFETY: the out parameter is a local; the other calls take any handle.
        unsafe {
            GetCursorPos(&mut at).is_ok()
                && hwnd(self.owner).is_some_and(|w| GetAncestor(WindowFromPoint(at), GA_ROOT) != w)
        }
    }

    fn step(&self, escape: bool, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape {
            return DRAGDROP_S_CANCEL;
        }
        let outside = self.mouse_is_outside();
        if keys.0 & MK_LBUTTON.0 == 0 {
            // Let go over the window it comes from: nothing is meant to happen.
            self.dropped.set(outside);
            return if outside { DRAGDROP_S_DROP } else { DRAGDROP_S_CANCEL };
        }
        if outside && self.hide.replace(false) {
            window::set_cloaked(self.owner, true);
        }
        S_OK
    }
}

unsafe extern "system" fn query_interface(this: This, iid: *const GUID, out: *mut This) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM passes valid pointers; checked for null above.
    unsafe {
        if *iid == IUnknown::IID || *iid == IDropSource::IID {
            add_ref(this);
            *out = this;
            S_OK
        } else {
            *out = std::ptr::null_mut();
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn add_ref(this: This) -> u32 {
    // SAFETY: `this` is a live Source.
    let references = unsafe { &(*this.cast::<Source>()).references };
    references.set(references.get() + 1);
    references.get()
}

unsafe extern "system" fn release(this: This) -> u32 {
    // SAFETY: `this` is a live Source; the last release frees the box exactly once.
    unsafe {
        let left = (*this.cast::<Source>()).references.get() - 1;
        (*this.cast::<Source>()).references.set(left);
        if left == 0 {
            drop(Box::from_raw(this.cast::<Source>()));
        }
        left
    }
}

unsafe extern "system" fn query_continue(this: This, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
    // SAFETY: `this` is a live Source.
    unsafe { (*this.cast::<Source>()).step(escape.as_bool(), keys) }
}

unsafe extern "system" fn give_feedback(_: This, _: DROPEFFECT) -> HRESULT {
    DRAGDROP_S_USEDEFAULTCURSORS
}

static VTABLE: IDropSource_Vtbl = IDropSource_Vtbl {
    base__: IUnknown_Vtbl { QueryInterface: query_interface, AddRef: add_ref, Release: release },
    QueryContinueDrag: query_continue,
    GiveFeedback: give_feedback,
};

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::ReleaseStgMedium;
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

    /// What every program that takes files asks for, also for files of different folders.
    #[test]
    fn a_drag_offers_the_paths() {
        let root = std::env::temp_dir().join(format!("fynder-drag-{}", std::process::id()));
        let files = [root.join("a").join("one.txt"), root.join("b").join("zwei ü.txt")];
        for f in &files {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        }
        let wanted = [files[0].clone(), root.join("gone.txt"), files[1].clone()];
        let prepared = std::thread::spawn(move || prepare(&wanted)).join().unwrap().expect("two are there");
        assert_eq!(prepared.lists.len(), 2);
        let _com = ComGuard::new();
        let data = data_object(&prepared).unwrap();
        // SAFETY: CF_HDROP in global memory, which DragQueryFileW reads; freed once.
        let names: Vec<String> = unsafe {
            let mut medium = data.GetData(&file_list()).unwrap();
            let drop = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(drop, u32::MAX, None);
            let names = (0..count)
                .map(|i| {
                    let mut name = [0u16; 512];
                    let len = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                    String::from_utf16_lossy(&name[..len])
                })
                .collect();
            ReleaseStgMedium(&mut medium);
            names
        };
        let short = |p: &str| p.rsplit('\\').next().unwrap().to_string();
        assert_eq!(names.iter().map(|n| short(n)).collect::<Vec<_>>(), ["one.txt", "zwei ü.txt"]);
        assert!(prepare(&[root.join("gone.txt")]).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn letting_go_ends_the_drag() {
        // Without a window the mouse counts as inside, so nothing is dropped.
        let source = Source {
            vtbl: &VTABLE,
            references: Cell::new(1),
            owner: 0,
            hide: Cell::new(true),
            dropped: Cell::new(false),
        };
        assert_eq!(source.step(false, MK_LBUTTON), S_OK);
        assert_eq!(source.step(true, MK_LBUTTON), DRAGDROP_S_CANCEL);
        assert_eq!(source.step(false, MODIFIERKEYS_FLAGS(0)), DRAGDROP_S_CANCEL);
        assert!(!source.dropped.get());
    }
}
