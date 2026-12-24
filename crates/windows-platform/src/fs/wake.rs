//! Sleeping in the kernel until I/O completes or the engine interrupts, without time slices.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::time::Instant;

use index_engine::provider::on_interrupt;
use search_core::CancelToken;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects};

/// The event that an interrupt sets. Shared with the wake-up call, so it outlives every use.
pub(crate) struct Wake(Arc<OwnedHandle>);

fn raw(h: &OwnedHandle) -> HANDLE {
    HANDLE(h.as_raw_handle())
}

impl Wake {
    pub fn new() -> io::Result<Wake> {
        // SAFETY: an unnamed manual reset event with default security.
        let event =
            unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(super::nt::win_error)?;
        // SAFETY: a fresh handle that nothing else owns.
        Ok(Wake(Arc::new(unsafe { OwnedHandle::from_raw_handle(event.0) })))
    }

    /// True once `io` is signalled; false when `deadline` passes or `cancel` fires first.
    pub fn wait(&self, io: Option<HANDLE>, deadline: Instant, cancel: &CancelToken) -> io::Result<bool> {
        let event = self.0.clone();
        let _hook = on_interrupt(move || {
            // SAFETY: the event lives as long as this closure.
            let _ = unsafe { SetEvent(raw(&event)) };
        });
        let own = raw(&self.0);
        let handles = [io.unwrap_or(own), own];
        let handles = &handles[usize::from(io.is_none())..];
        loop {
            // SAFETY: a live event handle.
            unsafe { ResetEvent(own) }.map_err(super::nt::win_error)?;
            if cancel.is_cancelled() {
                return Ok(false);
            }
            // Rounded up, so that the deadline has passed after a timeout.
            let left = deadline.saturating_duration_since(Instant::now());
            let ms = left.as_micros().div_ceil(1000).min(u128::from(u32::MAX - 1)) as u32;
            // SAFETY: the caller keeps `io` open during the call; `own` is ours.
            let signal = unsafe { WaitForMultipleObjects(handles, false, ms) };
            if signal == WAIT_TIMEOUT {
                return Ok(false);
            }
            let index = signal.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if index >= handles.len() {
                return Err(io::Error::last_os_error());
            }
            if io.is_some() && index == 0 {
                return Ok(true);
            }
            // Woken: the next round tells a late call for an older token from a real cancel.
        }
    }
}
