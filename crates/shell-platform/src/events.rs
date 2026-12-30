//! Out-of-context WinEvent subscription; no DLL injection or process attachment.
use std::{
    io,
    ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicIsize, Ordering},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::GetCurrentThreadId,
    UI::{Accessibility::*, WindowsAndMessaging::*},
};
/// Coalesced wake-up only, never carries a pointer to model or cross-process data.
pub const WINDOWS_CHANGED: u32 = WM_APP + 51;
static DEST: AtomicIsize = AtomicIsize::new(0);
static NOTIFIED: AtomicBool = AtomicBool::new(false);
unsafe extern "system" fn hook(
    _: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    obj: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if hwnd.is_null() || obj != 0 || child != 0 {
        return;
    }
    let dest = DEST.load(Ordering::Relaxed);
    if dest != 0
        && !NOTIFIED.swap(true, Ordering::Relaxed)
        && unsafe { PostMessageW(dest as HWND, WINDOWS_CHANGED, 0, 0) } == 0
    {
        NOTIFIED.store(false, Ordering::Relaxed);
    }
}
pub struct WindowEvents(Vec<HWINEVENTHOOK>);
impl Drop for WindowEvents {
    fn drop(&mut self) {
        DEST.store(0, Ordering::Relaxed);
        NOTIFIED.store(false, Ordering::Relaxed);
        for h in self.0.drain(..) {
            unsafe {
                UnhookWinEvent(h);
            }
        }
    }
}
impl WindowEvents {
    pub fn acknowledge(&self) {
        NOTIFIED.store(false, Ordering::Relaxed);
    }
    /// Reserve one listener in the GUI thread/process. A failed partial install unhooks everything.
    pub fn install(target: isize) -> io::Result<Self> {
        let hwnd = target as HWND;
        let mut owner = 0u32;
        // No ownership transfer: this HWND must be owned by the currently pumping thread.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        if hwnd.is_null()
            || owner != std::process::id()
            || thread != unsafe { GetCurrentThreadId() }
        {
            return Err(io::Error::other(
                "event target is not a window on this thread",
            ));
        }
        if DEST
            .compare_exchange(0, target, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return Err(io::Error::other("window event listener already installed"));
        }
        let mut list = Self(Vec::new());
        for (lo, hi) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_REORDER),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        ] {
            let h = unsafe {
                SetWinEventHook(
                    lo,
                    hi,
                    null_mut(),
                    Some(hook),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            list.0.push(h);
        }
        Ok(list)
    }
}
