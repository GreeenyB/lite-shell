//! Optional documented DWM attributes only, for our own top-level window.
//! Microsoft Learn:
//! https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute
//! https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type
//! https://learn.microsoft.com/windows/win32/api/dwmapi/nf-dwmapi-dwmextendframeintoclientarea
//! https://learn.microsoft.com/windows/win32/devnotes/rtlgetversion
//! A successful request doesn't override OS contrast, material or composition
//! policy, and is not proof of actual acrylic/Mica rendered on a machine.
use std::{
    cell::Cell,
    ffi::c_void,
    mem::{size_of, zeroed},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{BOOL, HWND},
    Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmIsCompositionEnabled, DwmSetWindowAttribute},
    System::Threading::GetCurrentThreadId,
    UI::{Controls::MARGINS, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassKind {
    Dock,
    Files,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassMode {
    Opaque,
    /// Backdrop requested; client rendering and OS policy may still be opaque.
    Backdrop,
    /// The window's entire redirection bitmap must now be premultiplied BGRA.
    PerPixel,
    /// Previously enabled alpha or negative margins could not be reset. Do not paint raw GDI;
    /// close/destroy the owned window and let normal recovery run.
    ResetFailed,
}

// Documented values for Windows SDK revisions newer than windows-sys 0.59.
const DARK: u32 = 20;
const CORNER: u32 = 33;
const BORDER: u32 = 34;
const BACKDROP: u32 = 38;
const ALPHA: u32 = 39;
const BACKDROP_BUILD: u32 = 22621;
const ALPHA_BUILD: u32 = 26100;
// Track our one dock HWND in this GUI thread. Never infer success of turning
// off alpha just because an older SDK omitted the constant.
thread_local! {
    static ALPHA_WINDOW:Cell<isize>=const{Cell::new(0)};
    static MARGIN_WINDOW:Cell<isize>=const{Cell::new(0)};
}

#[repr(C)]
struct VersionInfo {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    csd: [u16; 128],
}
#[link(name = "ntdll")]
extern "system" {
    fn RtlGetVersion(info: *mut VersionInfo) -> i32;
}

fn os_build() -> Option<u32> {
    let mut v: VersionInfo = unsafe { zeroed() };
    v.size = size_of::<VersionInfo>() as u32;
    // RtlGetVersion reports the actual version independently of GetVersionEx
    // compatibility manifests; HRESULTs still decide feature availability.
    if unsafe { RtlGetVersion(&mut v) } < 0 || v.major < 10 {
        None
    } else {
        Some(v.build)
    }
}

#[repr(C)]
struct HighContrast {
    size: u32,
    flags: u32,
    default_scheme: *mut u16,
}
fn high_contrast() -> bool {
    let mut h = HighContrast {
        size: size_of::<HighContrast>() as u32,
        flags: 0,
        default_scheme: null_mut(),
    };
    // SPI_GETHIGHCONTRAST (0x0042), HCF_HIGHCONTRASTON (1). Read only;
    // no SPIF flags or change of any user setting.
    unsafe {
        SystemParametersInfoW(0x0042, h.size, &mut h as *mut _ as *mut c_void, 0) == 0
            || h.flags & 1 != 0
    }
}

fn set(h: HWND, attr: u32, value: u32) -> bool {
    unsafe {
        DwmSetWindowAttribute(
            h,
            attr,
            &value as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        ) >= 0
    }
}
fn margins(h: HWND, n: i32) -> bool {
    let m = MARGINS {
        cxLeftWidth: n,
        cxRightWidth: n,
        cyTopHeight: n,
        cyBottomHeight: n,
    };
    unsafe { DwmExtendFrameIntoClientArea(h, &m) >= 0 }
}
fn tracked(h: HWND) -> bool {
    ALPHA_WINDOW.get() == h as isize
}
fn reset(h: HWND, build: u32) -> GlassMode {
    // Disable alpha before switching renderer to opaque. If it was ever
    // successfully enabled and reset cannot be confirmed, fail closed.
    if tracked(h) {
        if !set(h, ALPHA, 0) {
            return GlassMode::ResetFailed;
        }
        ALPHA_WINDOW.set(0);
    } else if build >= ALPHA_BUILD {
        // Not enabled by us; unsupported/failing disable is harmless here.
        let _ = set(h, ALPHA, 0);
    }
    if MARGIN_WINDOW.get() == h as isize {
        if !margins(h, 0) {
            return GlassMode::ResetFailed;
        }
        MARGIN_WINDOW.set(0);
    } else {
        let _ = margins(h, 0);
    }
    if build >= BACKDROP_BUILD {
        let _ = set(h, BACKDROP, 1);
    }
    if build >= 22000 {
        let _ = set(h, CORNER, 0);
        let _ = set(h, BORDER, 0xffffffff);
        let _ = set(h, DARK, 0);
    }
    GlassMode::Opaque
}

/// Configure only a process-owned top-level HWND on its creator thread.
/// Must be called before showing it or painting the new surface. Dock
/// requires full premultiplied rendering, not ordinary GDI or layered mode;
/// Files never uses redirection alpha or negative margins.
pub fn configure_glass(hwnd: isize, enabled: bool, dark: bool, kind: GlassKind) -> GlassMode {
    let h = hwnd as HWND;
    if h.is_null() {
        return GlassMode::Opaque;
    }
    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(h, &mut pid) };
    if pid != std::process::id()
        || tid != unsafe { GetCurrentThreadId() }
        || unsafe { GetAncestor(h, GA_ROOT) } != h
    {
        return GlassMode::Opaque;
    }
    let build = os_build().unwrap_or(0);
    let extra = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32;
    // Never combine system material/per-pixel redirection with layered
    // windows or windows which deliberately omit a redirection bitmap.
    if !enabled
        || extra & (WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP) != 0
        || build < BACKDROP_BUILD
        || high_contrast()
    {
        return reset(h, build);
    }
    let mut composition: BOOL = 0;
    if unsafe { DwmIsCompositionEnabled(&mut composition) } < 0 || composition == 0 {
        return reset(h, build);
    }
    if reset(h, build) == GlassMode::ResetFailed {
        return GlassMode::ResetFailed;
    }
    let use_alpha = kind == GlassKind::Dock && build >= ALPHA_BUILD;
    // Non-client styling is harmless to opaque child controls. For files,
    // keep all margins zero and never alter the alpha interpretation.
    let material = if kind == GlassKind::Dock { 3 } else { 2 };
    if !set(h, DARK, u32::from(dark))
        || !set(h, CORNER, if kind == GlassKind::Dock { 1 } else { 2 })
        || (kind == GlassKind::Dock && !set(h, BORDER, 0xfffffffe))
        || !set(h, BACKDROP, material)
        || !margins(h, if use_alpha { -1 } else { 0 })
    {
        return reset(h, build);
    }
    if use_alpha {
        // Negative margins just succeeded. Track that fact separately so
        // fallback cannot paint ordinary GDI into an unreset glass frame.
        MARGIN_WINDOW.set(hwnd);
        // Alpha is the last mutation: no later operation can leave an
        // unexpected premultiplied requirement on a failed setup.
        if !set(h, ALPHA, 1) {
            return reset(h, build);
        }
        ALPHA_WINDOW.set(hwnd);
        GlassMode::PerPixel
    } else {
        GlassMode::Backdrop
    }
}
