//! `IFileOperationProgressSink`: one vetoes any delete Windows would make permanent, one writes down what
//! was really copied or moved.
//!
//! Written against the raw vtable because `windows::core::implement` needs a direct `windows-core`
//! dependency, which this crate does not have.
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{fence, AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::{IUnknown, IUnknown_Vtbl, Interface, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{E_ABORT, E_NOINTERFACE, E_POINTER, S_OK};
use windows::Win32::UI::Shell::{
    IFileOperationProgressSink, IFileOperationProgressSink_Vtbl, IShellItem, SIGDN_FILESYSPATH,
    TSF_DELETE_RECYCLE_IF_POSSIBLE,
};

use super::take_path;

type This = *mut c_void;

/// Where items were and where they are now, in the order in which it happened. Also the contents of folders.
pub(crate) type Log = Arc<Mutex<Vec<(PathBuf, PathBuf)>>>;

#[repr(C)]
struct Sink {
    vtbl: *const IFileOperationProgressSink_Vtbl,
    references: AtomicU32,
    refused: Arc<AtomicBool>,
    log: Option<Log>,
}

/// `refused` is set when a permanent delete was stopped.
pub(crate) fn recycle_only(refused: Arc<AtomicBool>) -> IFileOperationProgressSink {
    make(refused, None)
}

/// Writes every finished copy and move into `log`.
pub(crate) fn recorder(log: Log) -> IFileOperationProgressSink {
    make(Arc::default(), Some(log))
}

fn make(refused: Arc<AtomicBool>, log: Option<Log>) -> IFileOperationProgressSink {
    let sink = Box::new(Sink { vtbl: &VTABLE, references: AtomicU32::new(1), refused, log });
    // SAFETY: the box starts with a vtable pointer of the right layout and holds the one reference
    // that the returned interface now owns.
    unsafe { IFileOperationProgressSink::from_raw(Box::into_raw(sink).cast()) }
}

unsafe extern "system" fn query_interface(this: This, iid: *const GUID, out: *mut This) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM passes valid pointers; checked for null above.
    unsafe {
        if *iid == IUnknown::IID || *iid == IFileOperationProgressSink::IID {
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
    // SAFETY: `this` is a live Sink.
    unsafe { (*this.cast::<Sink>()).references.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn release(this: This) -> u32 {
    // SAFETY: `this` is a live Sink; the last release frees the box exactly once.
    unsafe {
        let left = (*this.cast::<Sink>()).references.fetch_sub(1, Ordering::Release) - 1;
        if left == 0 {
            fence(Ordering::Acquire);
            drop(Box::from_raw(this.cast::<Sink>()));
        }
        left
    }
}

unsafe extern "system" fn pre_delete(this: This, flags: u32, _: This) -> HRESULT {
    if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0 {
        return S_OK;
    }
    // SAFETY: `this` is a live Sink.
    unsafe { (*this.cast::<Sink>()).refused.store(true, Ordering::Relaxed) };
    E_ABORT
}

// Every other notification is accepted.
unsafe extern "system" fn start(_: This) -> HRESULT {
    S_OK
}
unsafe extern "system" fn finish(_: This, _: HRESULT) -> HRESULT {
    S_OK
}
unsafe extern "system" fn pre_rename(_: This, _: u32, _: This, _: PCWSTR) -> HRESULT {
    S_OK
}
unsafe extern "system" fn post_rename(_: This, _: u32, _: This, _: PCWSTR, _: HRESULT, _: This) -> HRESULT {
    S_OK
}
unsafe extern "system" fn pre_transfer(_: This, _: u32, _: This, _: This, _: PCWSTR) -> HRESULT {
    S_OK
}
unsafe extern "system" fn post_transfer(
    this: This,
    _: u32,
    item: This,
    _: This,
    _: PCWSTR,
    result: HRESULT,
    new: This,
) -> HRESULT {
    // SAFETY: `this` is a live Sink. The items are null or live for this call, and only borrowed.
    unsafe {
        let Some(log) = &(*this.cast::<Sink>()).log else { return S_OK };
        let path = |raw: &This| {
            let item = IShellItem::from_raw_borrowed(raw)?;
            item.GetDisplayName(SIGDN_FILESYSPATH).ok().map(|p| take_path(p))
        };
        // Without a new item it was skipped.
        if result.is_ok() {
            if let (Some(from), Some(to)) = (path(&item), path(&new)) {
                log.lock().unwrap_or_else(|e| e.into_inner()).push((from, to));
            }
        }
    }
    S_OK
}
unsafe extern "system" fn post_delete(_: This, _: u32, _: This, _: HRESULT, _: This) -> HRESULT {
    S_OK
}
unsafe extern "system" fn post_new(
    _: This,
    _: u32,
    _: This,
    _: PCWSTR,
    _: PCWSTR,
    _: u32,
    _: HRESULT,
    _: This,
) -> HRESULT {
    S_OK
}
unsafe extern "system" fn progress(_: This, _: u32, _: u32) -> HRESULT {
    S_OK
}

static VTABLE: IFileOperationProgressSink_Vtbl = IFileOperationProgressSink_Vtbl {
    base__: IUnknown_Vtbl { QueryInterface: query_interface, AddRef: add_ref, Release: release },
    StartOperations: start,
    FinishOperations: finish,
    PreRenameItem: pre_rename,
    PostRenameItem: post_rename,
    PreMoveItem: pre_transfer,
    PostMoveItem: post_transfer,
    PreCopyItem: pre_transfer,
    PostCopyItem: post_transfer,
    PreDeleteItem: pre_delete,
    PostDeleteItem: post_delete,
    PreNewItem: pre_rename,
    PostNewItem: post_new,
    UpdateProgress: progress,
    ResetTimer: start,
    PauseTimer: start,
    ResumeTimer: start,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vetoes_permanent_delete_only() {
        let refused = Arc::new(AtomicBool::new(false));
        let sink = recycle_only(refused.clone());
        // SAFETY: calls through the vtable with a null item, which is not used.
        unsafe {
            let recyclable = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
            assert!(sink.PreDeleteItem(recyclable, None).is_ok());
            assert!(!refused.load(Ordering::Relaxed));
            assert!(sink.PreDeleteItem(0, None).is_err());
            assert!(refused.load(Ordering::Relaxed));
        }
        let other: IUnknown = sink.cast().expect("IUnknown");
        drop(sink);
        drop(other);
        assert_eq!(Arc::strong_count(&refused), 1);
    }
}
