//! Optional documented DWM attributes only, for our own top-level window.
//! Microsoft Learn:
//! https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute
//! https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type
//! https://learn.microsoft.com/windows/win32/api/dwmapi/nf-dwmapi-dwmextendframeintoclientarea
//! https://learn.microsoft.com/windows/win32/devnotes/rtlgetversion
//! Dock translucency is an explicitly shaped redirection bitmap, with no
//! independent system backdrop rectangle. It is not an Acrylic/blur request.
//! Files may request Mica; actual DWM appearance remains OS-policy dependent.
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
    /// Previously enabled redirection alpha could not be reset. Do not paint
    /// raw GDI; close the owned window and let normal recovery run.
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
const BACKDROP_NONE: u32 = 1; // DWMSBT_NONE
const BACKDROP_MAINWINDOW: u32 = 2; // DWMSBT_MAINWINDOW (Mica)
const CORNER_DONOTROUND: u32 = 1; // DWMWCP_DONOTROUND
const CORNER_ROUND: u32 = 2; // DWMWCP_ROUND
const BORDER_NONE: u32 = 0xfffffffe; // DWMWA_COLOR_NONE
const COLOR_DEFAULT: u32 = 0xffffffff; // DWMWA_COLOR_DEFAULT
                                       // Track our one dock HWND in this GUI thread. Never infer success of turning
                                       // off alpha just because an older SDK omitted the constant.
thread_local! {
    static ALPHA_WINDOW:Cell<isize>=const{Cell::new(0)};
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
fn reset(h: HWND, build: u32, kind: GlassKind) -> GlassMode {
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
    // This version never sets negative extended-frame margins. Clear any
    // ordinary non-client extension before the opaque renderer resumes.
    let _ = margins(h, 0);
    if build >= BACKDROP_BUILD {
        let _ = set(h, BACKDROP, BACKDROP_NONE);
    }
    if build >= 22000 {
        if kind == GlassKind::Dock {
            // The explicitly owned region defines the dock silhouette even in
            // opaque fallback; avoid a competing automatically rounded frame.
            let _ = set(h, CORNER, CORNER_DONOTROUND);
            let _ = set(h, BORDER, BORDER_NONE);
        } else {
            let _ = set(h, CORNER, 0);
            let _ = set(h, BORDER, COLOR_DEFAULT);
        }
        let _ = set(h, DARK, 0);
    }
    GlassMode::Opaque
}

/// Configure only a process-owned top-level HWND on its creator thread.
/// Must be called before showing it or painting the new surface. Dock
/// requires full premultiplied rendering, no automatic system material,
/// and zero extended-frame margins. Files requests its separate normal
/// Mica backdrop, never redirection alpha. No layered mode.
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
        || (kind == GlassKind::Dock && build < ALPHA_BUILD)
        || high_contrast()
    {
        return reset(h, build, kind);
    }
    let mut composition: BOOL = 0;
    if unsafe { DwmIsCompositionEnabled(&mut composition) } < 0 || composition == 0 {
        return reset(h, build, kind);
    }
    if reset(h, build, kind) == GlassMode::ResetFailed {
        return GlassMode::ResetFailed;
    }
    if kind == GlassKind::Dock {
        // A previously enabled mode was reset above. Preflight a disabled
        // request before any alpha-enable attempt: unsupported attr39 on a
        // nominally new OS now safely falls back, since we have never armed it.
        if !set(h, ALPHA, 0) {
            return reset(h, build, kind);
        }
        // Win11 26100+ documented per-pixel redirection. Disable the
        // separate system backdrop: even correctly transparent corner pixels
        // must not reveal an independent Acrylic rectangle. No negative
        // DwmExtendFrameIntoClientArea margins and no layered window.
        if !set(h, DARK, u32::from(dark))
            || !set(h, CORNER, CORNER_DONOTROUND)
            || !set(h, BORDER, BORDER_NONE)
            || !set(h, BACKDROP, BACKDROP_NONE)
            || !margins(h, 0)
        {
            return reset(h, build, kind);
        }
        // Alpha is the final OS mutation. Track even the attempt so an
        // ambiguous failure must be followed by a confirmed disable or close.
        ALPHA_WINDOW.set(hwnd);
        if !set(h, ALPHA, 1) {
            return reset(h, build, kind);
        }
        GlassMode::PerPixel
    } else {
        // The file manager retains a normal document-window Mica request.
        if !set(h, DARK, u32::from(dark))
            || !set(h, CORNER, CORNER_ROUND)
            || !set(h, BACKDROP, BACKDROP_MAINWINDOW)
            || !margins(h, 0)
        {
            return reset(h, build, kind);
        }
        GlassMode::Backdrop
    }
}
