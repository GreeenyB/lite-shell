//! Native GDI bar. Model updates occur only in the main pump. WndProc reads a
//! frame snapshot and queues immutable, bounded click identities (never pointers).
use super::{
    dock::{self, Content},
    layout::{font_height, format_clock, menu, Item, LaunchSlot, Slots},
    stable_windows, BarModule,
};
use shell_core::{
    Action, ClockFormat, Context, Density, DockLayout, Edge, Event, Module, PinnedApp, Theme,
    WindowInfo, WindowStyle,
};
use shell_platform::{
    configure_glass, AppBar, GlassKind, GlassMode, Instance, Replacement, WindowAction,
    WindowEvents, WINDOWS_CHANGED as CHANGE,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io,
    io::Write as _,
    mem::{size_of, zeroed},
    panic::{catch_unwind, AssertUnwindSafe},
    process::{Command, Stdio},
    ptr::{null, null_mut},
    rc::Rc,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetLocalTime},
    UI::{
        Controls::{
            InitCommonControlsEx, ICC_BAR_CLASSES, INITCOMMONCONTROLSEX, TTF_TRACK, TTM_ADDTOOLW,
            TTM_SETMAXTIPWIDTH, TTM_TRACKACTIVATE, TTM_TRACKPOSITION, TTS_ALWAYSTIP, TTS_NOPREFIX,
            TTTOOLINFOW, WM_MOUSEHOVER, WM_MOUSELEAVE,
        },
        HiDpi::{
            GetDpiForWindow, SetProcessDpiAwarenessContext,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        },
        Input::KeyboardAndMouse::{
            TrackMouseEvent, TME_CANCEL, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT,
        },
        WindowsAndMessaging::*,
    },
};

#[path = "renderer.rs"]
mod renderer;

const CLICK: u32 = WM_APP + 52;
const REPOSITION: u32 = WM_APP + 53;
const CALLBACK: u32 = WM_APP + 54;
const STOP: u32 = WM_APP + 55;
const TIP_REFRESH: u32 = WM_APP + 56;
const DISPLAY_CHANGE: u32 = WM_APP + 57;
const TIP_HOVER: u32 = WM_APP + 58;
const GLASS_OFF: u32 = WM_APP + 59;
const REFRESH: usize = 0x432;
const HEALTH: usize = 0x431;
const ICON_CAP: usize = 64;
const ICONS_PER_FRAME: usize = 4;
const VISIBLE_ICON_CAP: usize = 32;
const HIT_CAP: usize = 32;
const TIP_CAP: usize = 64;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn fail(msg: &str) -> io::Error {
    io::Error::other(msg)
}
#[derive(Clone, Copy)]
struct Colors {
    bg: u32,
    text: u32,
    muted: u32,
    focus: u32,
    pin: u32,
    danger: u32,
    active_marker: u32,
    hover: u32,
    pin_marker: u32,
}
fn colors(t: Theme) -> Colors {
    match t {
        Theme::Dark => Colors {
            bg: 0x1e1612,
            text: 0xfaf7f5,
            muted: 0xc3b4aa,
            focus: 0x6c4b34,
            pin: 0x32261e,
            danger: 0x2e2a70,
            active_marker: 0xffb96c,
            hover: 0x3f3129,
            pin_marker: 0xd8b689,
        },
        Theme::Light => Colors {
            bg: 0xfcf8f5,
            text: 0x291c14,
            muted: 0x635043,
            focus: 0xffe5d0,
            pin: 0xf8eee7,
            danger: 0xe1dfff,
            active_marker: 0xb95d18,
            hover: 0xf7ebe1,
            pin_marker: 0x426548,
        },
        Theme::Contrast => Colors {
            bg: 0x000000,
            text: 0xffffff,
            muted: 0xf0f0f0,
            focus: 0x383838,
            pin: 0x242424,
            danger: 0x424242,
            active_marker: 0xffffff,
            hover: 0x595959,
            pin_marker: 0xf0f0f0,
        },
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    id: isize,
    pid: u32,
}
impl From<&WindowInfo> for Identity {
    fn from(w: &WindowInfo) -> Self {
        Self {
            id: w.id,
            pid: w.pid,
        }
    }
}
fn matches_window(w: &WindowInfo, id: Identity) -> bool {
    Identity::from(w) == id
}

struct OwnedIcon(HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}
fn icon_for(id: Identity) -> Option<Rc<OwnedIcon>> {
    let hwnd = id.id as HWND;
    unsafe {
        let mut pid = 0;
        if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid != id.pid {
            return None;
        }
        // One external window-message query, capped at 12ms. No shell icon
        // handlers, COM, remote process injection, image loads, or filesystem scans.
        let mut raw = 0usize;
        let ok = SendMessageTimeoutW(
            hwnd,
            WM_GETICON,
            ICON_SMALL2 as usize,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            12,
            &mut raw,
        );
        if ok == 0 {
            raw = 0;
        }
        if raw == 0 {
            raw = GetClassLongPtrW(hwnd, GCLP_HICONSM) as usize;
        }
        if raw == 0 {
            raw = GetClassLongPtrW(hwnd, GCLP_HICON) as usize;
        }
        if raw == 0 {
            return None;
        }
        // Borrowed window/class icons may disappear; only retain our own copy.
        let mut owner = 0;
        if GetWindowThreadProcessId(hwnd, &mut owner) == 0 || owner != id.pid {
            return None;
        }
        let owned = CopyIcon(raw as HICON);
        if owned.is_null() {
            None
        } else {
            Some(Rc::new(OwnedIcon(owned)))
        }
    }
}
#[derive(Default)]
struct IconCache {
    entries: VecDeque<(Identity, Option<Rc<OwnedIcon>>)>,
}
impl IconCache {
    fn retain_live(&mut self, windows: &[WindowInfo]) {
        self.entries
            .retain(|(id, _)| windows.iter().any(|w| matches_window(w, *id)));
    }
    fn get(
        &mut self,
        id: Identity,
        budget: &mut usize,
        pending: &mut bool,
    ) -> Option<Rc<OwnedIcon>> {
        if let Some(i) = self.entries.iter().position(|v| v.0 == id) {
            let item = self.entries.remove(i).expect("known cache index");
            let icon = item.1.clone();
            self.entries.push_back(item);
            return icon;
        }
        if *budget == 0 {
            *pending = true;
            return None;
        }
        *budget -= 1;
        let icon = icon_for(id);
        if self.entries.len() >= ICON_CAP {
            self.entries.pop_front();
        }
        // Negative cache prevents repeated timeouts for windows with no usable icon.
        self.entries.push_back((id, icon.clone()));
        icon
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Button {
    Left,
    Middle,
    Right,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Target {
    None,
    Files,
    LaunchMenu,
    Pin(usize),
    Window(Identity),
    More,
    Exit,
    Cancel,
    WindowCommand(Identity, WindowAction),
}
#[derive(Clone, Copy)]
struct HitBox {
    left: i32,
    right: i32,
    target: Target,
}
struct Tile {
    hit: HitBox,
    label: String,
    icon: Option<Rc<OwnedIcon>>,
    kind: Item,
    active: bool,
}
struct Frame {
    tiles: Vec<Tile>,
    palette: Colors,
    width: i32,
    height: i32,
    dpi: u32,
    radius: i32,
    dark: bool,
    style: WindowStyle,
}
/// Only visible, actually ellipsized window labels become native tooltip tools.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TipCandidate {
    left: i32,
    right: i32,
    height: i32,
    identity: Identity,
    label: String,
}
struct NativeTips {
    hwnd: HWND,
    texts: Vec<Box<[u16]>>,
}
impl NativeTips {
    fn create(parent: HWND, c: &TipCandidate, dpi: u32, point: POINT) -> io::Result<Self> {
        unsafe {
            let init = INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_BAR_CLASSES,
            };
            if InitCommonControlsEx(&init) == 0 {
                return Err(fail("native tooltip controls unavailable"));
            }
            let class = wide("tooltips_class32");
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                class.as_ptr(),
                null(),
                WS_POPUP | TTS_NOPREFIX | TTS_ALWAYSTIP,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                parent,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            // Allocate and own this one title before registration. Even if a
            // failed control partially retained it, NativeTips drops the HWND
            // before freeing its UTF-16 backing storage.
            let mut tips = Self {
                hwnd,
                texts: vec![wide(&c.label).into_boxed_slice()],
            };
            SendMessageW(hwnd, TTM_SETMAXTIPWIDTH, 0, scale(640, dpi) as isize);
            let mut tool: TTTOOLINFOW = zeroed();
            tool.cbSize = size_of::<TTTOOLINFOW>() as u32;
            tool.uFlags = TTF_TRACK;
            tool.hwnd = parent;
            tool.uId = 1;
            tool.rect = RECT {
                left: c.left,
                top: 0,
                right: c.right,
                bottom: c.height,
            };
            tool.lpszText = tips.texts[0].as_mut_ptr();
            if SendMessageW(hwnd, TTM_ADDTOOLW, 0, &tool as *const _ as isize) == 0 {
                return Err(fail("native tooltip tool rejected"));
            }
            // TTF_TRACK without TTF_ABSOLUTE allows the native control to
            // choose a nearby screen position rather than cover the cursor.
            let coords = u32::from(point.x as u16) | (u32::from(point.y as u16) << 16);
            SendMessageW(hwnd, TTM_TRACKPOSITION, 0, coords as isize);
            SendMessageW(hwnd, TTM_TRACKACTIVATE, 1, &tool as *const _ as isize);
            Ok(tips)
        }
    }
}
impl NativeTips {
    fn close(&mut self) -> bool {
        // Same GUI thread; successful DestroyWindow releases all tooltip
        // subclass/tool pointers before the title boxes are freed.
        unsafe {
            if !self.hwnd.is_null()
                && IsWindow(self.hwnd) != 0
                && DestroyWindow(self.hwnd) == 0
                && IsWindow(self.hwnd) != 0
            {
                return false;
            }
        }
        self.hwnd = null_mut();
        true
    }
}
impl Drop for NativeTips {
    fn drop(&mut self) {
        if !self.close() {
            // If USER32 refuses to destroy the control, preserve the title
            // storage before any diagnostic. The process exit reclaims it.
            std::mem::forget(std::mem::take(&mut self.texts));
            let _ = writeln!(io::stderr().lock(), "native tooltip destruction failed");
        }
    }
}
#[derive(Default)]
struct Tips {
    active: Option<TipCandidate>,
    native: Option<NativeTips>,
    disabled: bool,
}
impl Tips {
    fn hide(&mut self) {
        TIP_ACTIVE.set(None);
        self.active = None;
        // If destruction fails, retain the one HWND and owned text, hide it,
        // and permanently disable new tooltips in this process.
        if self.native.as_mut().is_some_and(|old| !old.close()) {
            self.disabled = true;
            if let Some(old) = self.native.as_ref() {
                unsafe {
                    ShowWindow(old.hwnd, SW_HIDE);
                }
            }
            let _ = writeln!(
                io::stderr().lock(),
                "native tooltip disabled after control cleanup failure"
            );
        } else {
            drop(self.native.take());
        }
    }
    fn show(&mut self, parent: HWND, expected: Identity) {
        if self.disabled {
            return;
        }
        let Some((candidate, point)) = candidate_at_cursor(parent) else {
            self.hide();
            return;
        };
        if candidate.identity != expected {
            return;
        }
        if self.active.as_ref() == Some(&candidate) {
            return;
        }
        self.hide();
        if self.disabled {
            return;
        }
        match NativeTips::create(parent, &candidate, dpi(parent), point) {
            Ok(t) => {
                TIP_ACTIVE.set(Some(candidate.identity));
                self.active = Some(candidate);
                self.native = Some(t);
            }
            Err(e) => {
                self.disabled = true;
                let _ = writeln!(io::stderr().lock(), "native title tooltip unavailable: {e}");
            }
        }
    }
    fn sync(&mut self, parent: HWND) {
        if let Some(active) = self.active.as_ref() {
            if !candidate_at_cursor(parent).is_some_and(|(current, _)| current == *active) {
                self.hide();
            }
        }
    }
}
fn candidate_at_cursor(parent: HWND) -> Option<(TipCandidate, POINT)> {
    unsafe {
        let mut screen: POINT = zeroed();
        if GetCursorPos(&mut screen) == 0 || WindowFromPoint(screen) != parent {
            return None;
        }
        let mut local = screen;
        if ScreenToClient(parent, &mut local) == 0 {
            return None;
        }
        TIPS.with(|t| {
            t.borrow()
                .iter()
                .find(|c| {
                    local.x >= c.left && local.x < c.right && local.y >= 0 && local.y < c.height
                })
                .cloned()
        })
        .map(|c| (c, screen))
    }
}
fn notify_tip_refresh(h: HWND) {
    if TIP_ACTIVE.get().is_some()
        && !TIP_QUEUED.replace(true)
        && unsafe { PostMessageW(h, TIP_REFRESH, 0, 0) } == 0
    {
        TIP_QUEUED.set(false);
    }
}
fn track_hover(h: HWND, l: LPARAM) {
    let x = (l as u16) as i16 as i32;
    let y = ((l as usize >> 16) as u16) as i16 as i32;
    let previous = HOVER_POINT.replace(Some((x, y)));
    let target_changed = PAINTED.with(|p| {
        let p = p.borrow();
        let at = |pt: Option<(i32, i32)>| {
            pt.and_then(|(x, y)| {
                if y < 0 {
                    return None;
                }
                p.iter()
                    .find(|v| x >= v.left && x < v.right)
                    .map(|v| v.target)
                    .filter(|v| *v != Target::None)
            })
        };
        at(previous) != at(Some((x, y)))
    });
    if target_changed {
        unsafe {
            InvalidateRect(h, null(), 0);
        }
    }
    if !TRACK_LEAVE.get() {
        let mut e = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: h,
            dwHoverTime: 0,
        };
        if unsafe { TrackMouseEvent(&mut e) } != 0 {
            TRACK_LEAVE.set(true);
        }
    }
    let target = TIPS.with(|t| {
        t.borrow()
            .iter()
            .find(|c| x >= c.left && x < c.right && y >= 0 && y < c.height)
            .map(|c| c.identity)
    });
    let old = HOVER_TRACKED.get();
    if old != target {
        HOVER_READY.set(None);
        unsafe {
            if old.is_some() {
                let mut e = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_CANCEL | TME_HOVER,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut e);
            }
            HOVER_TRACKED.set(None);
            if target.is_some() {
                let mut e = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_HOVER,
                    hwndTrack: h,
                    dwHoverTime: 450,
                };
                if TrackMouseEvent(&mut e) != 0 {
                    HOVER_TRACKED.set(target);
                }
            }
        }
    }
    if TIP_ACTIVE.get() != target {
        notify_tip_refresh(h);
    }
}
thread_local! {
    static GLASS_ACTIVE:Cell<bool>=const{Cell::new(false)};
    static RESERVE_OWNER:Cell<isize>=const{Cell::new(0)};
    static TIPS:RefCell<Vec<TipCandidate>>=const {RefCell::new(Vec::new())};
    static HOVER_POINT:Cell<Option<(i32,i32)>>=const {Cell::new(None)};
    static TRACK_LEAVE:Cell<bool>=const {Cell::new(false)};
    static TIP_ACTIVE:Cell<Option<Identity>>=const {Cell::new(None)};
    static HOVER_TRACKED:Cell<Option<Identity>>=const {Cell::new(None)};
    static HOVER_READY:Cell<Option<Identity>>=const {Cell::new(None)};
    static TIP_QUEUED:Cell<bool>=const {Cell::new(false)};
    static FRAME:RefCell<Option<Frame>>=const {RefCell::new(None)};
    static PAINTED:RefCell<Vec<HitBox>>=const {RefCell::new(Vec::new())};
    static HITS:RefCell<VecDeque<(Button,Target)>>=const {RefCell::new(VecDeque::new())};
    static FONT:Cell<isize>=const {Cell::new(0)};
}

unsafe fn pill(dc: HDC, rect: &RECT, fill: u32, radius: i32) {
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    let brush = GetStockObject(DC_BRUSH);
    let pen = GetStockObject(NULL_PEN);
    let prev_b = SelectObject(dc, brush);
    let prev_p = SelectObject(dc, pen);
    SetDCBrushColor(dc, fill);
    RoundRect(
        dc,
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        radius.max(1) * 2,
        radius.max(1) * 2,
    );
    if !prev_p.is_null() {
        SelectObject(dc, prev_p);
    }
    if !prev_b.is_null() {
        SelectObject(dc, prev_b);
    }
}
/// Draw only dock content. Glass renderer calls this on two opaque backgrounds;
/// the ordinary GDI fallback calls it once on its solid rounded window.
unsafe fn draw_contents(dc: HDC, f: &Frame, collect_tips: bool) -> Vec<TipCandidate> {
    let font = FONT.get();
    let font = if font == 0 {
        GetStockObject(DEFAULT_GUI_FONT)
    } else {
        font as HGDIOBJ
    };
    let prev = SelectObject(dc, font);
    let bg = SetBkMode(dc, TRANSPARENT as i32);
    let mut clipped = Vec::new();
    let margin = scale(7, f.dpi).max(1);
    let pad = scale(6, f.dpi).min(f.height / 3).max(1);
    let radius = scale(10, f.dpi).max(1);
    for t in &f.tiles {
        let mut rect = RECT {
            left: t.hit.left,
            top: pad,
            right: t.hit.right,
            bottom: f.height - pad,
        };
        let hovered = t.hit.target != Target::None
            && HOVER_POINT
                .get()
                .is_some_and(|(x, y)| x >= t.hit.left && x < t.hit.right && y >= 0 && y < f.height);
        let background = if hovered && matches!(t.kind, Item::Close | Item::CloseWindow) {
            Some(f.palette.danger)
        } else if hovered {
            Some(f.palette.hover)
        } else if t.active {
            Some(f.palette.focus)
        } else if matches!(
            t.kind,
            Item::Pin(_)
                | Item::Files
                | Item::Launcher
                | Item::Close
                | Item::Restore
                | Item::Minimize
                | Item::CloseWindow
                | Item::Cancel
        ) {
            Some(f.palette.pin)
        } else {
            None
        };
        if let Some(color) = background {
            pill(dc, &rect, color, radius);
        }
        // Active task and pinned shortcut have clearly different small marks.
        if t.active {
            let w = scale(18, f.dpi).min((rect.right - rect.left).max(1));
            let x = rect.left + (rect.right - rect.left - w) / 2;
            let h = scale(3, f.dpi).max(1);
            let line = RECT {
                left: x,
                top: (f.height - h - 1).max(0),
                right: x + w,
                bottom: f.height - 1,
            };
            pill(dc, &line, f.palette.active_marker, h);
        }
        if matches!(t.kind, Item::Pin(_)) {
            let w = scale(12, f.dpi).min((rect.right - rect.left).max(1));
            let x = rect.left + (rect.right - rect.left - w) / 2;
            let h = scale(2, f.dpi).max(1);
            let mark = RECT {
                left: x,
                top: rect.top,
                right: x + w,
                bottom: rect.top + h,
            };
            pill(dc, &mark, f.palette.pin_marker, h);
        }
        let icon_only = matches!(t.kind, Item::Window(_)) && matches!(f.style, WindowStyle::Icons);
        let muted = match t.kind {
            Item::Clock | Item::MenuTarget => true,
            #[cfg(feature = "status")]
            Item::Status => true,
            _ => false,
        };
        SetTextColor(
            dc,
            if muted {
                f.palette.muted
            } else {
                f.palette.text
            },
        );
        let mut shown = t.label.as_str();
        let mut fallback = String::new();
        let align = if icon_only {
            if let Some(icon) = t.icon.as_ref() {
                let px = scale(26, f.dpi)
                    .min(rect.right - rect.left - 2)
                    .min(rect.bottom - rect.top - 2)
                    .max(1);
                DrawIconEx(
                    dc,
                    rect.left + (rect.right - rect.left - px) / 2,
                    rect.top + (rect.bottom - rect.top - px) / 2,
                    icon.0,
                    px,
                    px,
                    0,
                    null_mut(),
                    DI_NORMAL,
                );
                if let Target::Window(id) = t.hit.target {
                    if collect_tips && clipped.len() < TIP_CAP && !t.label.is_empty() {
                        clipped.push(TipCandidate {
                            left: t.hit.left,
                            right: t.hit.right,
                            height: f.height,
                            identity: id,
                            label: t.label.clone(),
                        });
                    }
                }
                continue;
            }
            if let Some(ch) = t.label.chars().find(|ch| !ch.is_whitespace()) {
                fallback.extend(ch.to_uppercase());
            }
            if fallback.is_empty() {
                fallback.push('?');
            }
            shown = &fallback;
            DT_CENTER
        } else if matches!(t.kind, Item::Pin(_) | Item::Window(_) | Item::MenuTarget) {
            rect.left += margin;
            rect.right -= margin;
            if let Some(icon) = t.icon.as_ref() {
                let px = scale(22, f.dpi).min(rect.bottom - rect.top - 2).max(1);
                if rect.right - rect.left >= px + margin + 8 {
                    DrawIconEx(
                        dc,
                        rect.left,
                        rect.top + (rect.bottom - rect.top - px) / 2,
                        icon.0,
                        px,
                        px,
                        0,
                        null_mut(),
                        DI_NORMAL,
                    );
                    rect.left += px + margin / 2;
                }
            }
            DT_LEFT
        } else {
            DT_CENTER
        };
        let text = wide(shown);
        if collect_tips && clipped.len() < TIP_CAP {
            if let Target::Window(id) = t.hit.target {
                let mut extent = zeroed();
                let measured =
                    GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut extent)
                        != 0;
                if !t.label.is_empty()
                    && (icon_only || !measured || extent.cx > rect.right - rect.left)
                {
                    clipped.push(TipCandidate {
                        left: t.hit.left,
                        right: t.hit.right,
                        height: f.height,
                        identity: id,
                        label: t.label.clone(),
                    });
                }
            }
        }
        if rect.right > rect.left && rect.bottom > rect.top {
            DrawTextW(
                dc,
                text.as_ptr(),
                (text.len() - 1) as i32,
                &mut rect,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }
    }
    if !prev.is_null() {
        SelectObject(dc, prev);
    }
    SetBkMode(dc, bg);
    clipped
}
fn clear_painted() {
    PAINTED.set(Vec::new());
    TIPS.set(Vec::new());
    HOVER_POINT.set(None);
    HOVER_TRACKED.set(None);
    HOVER_READY.set(None);
}
fn apply_region(hwnd: HWND, w: i32, h: i32, radius: i32) -> io::Result<()> {
    unsafe {
        // The opaque fallback needs a genuine rounded silhouette, not
        // transparent pixels in an unsupported redirection surface.
        let radius = radius.min(w / 2).min(h / 2);
        if radius <= 0 {
            return Ok(());
        }
        let shape = CreateRoundRectRgn(
            0,
            0,
            w.saturating_add(1),
            h.saturating_add(1),
            radius * 2,
            radius * 2,
        );
        if shape.is_null() {
            return Err(io::Error::last_os_error());
        }
        if SetWindowRgn(hwnd, shape, 1) == 0 {
            DeleteObject(shape as HGDIOBJ);
            return Err(io::Error::last_os_error());
        }
        // On success USER32 owns the region.
        Ok(())
    }
}
fn glass_off(h: HWND, dark: bool) -> io::Result<()> {
    if GLASS_ACTIVE.get() {
        if matches!(
            configure_glass(h as isize, false, dark, GlassKind::Dock),
            GlassMode::ResetFailed
        ) {
            return Err(fail("could not safely reset alpha redirection"));
        }
        GLASS_ACTIVE.set(false);
        renderer::clear();
    }
    Ok(())
}
unsafe fn paint(hwnd: HWND) {
    struct Painting(HWND, PAINTSTRUCT);
    impl Drop for Painting {
        fn drop(&mut self) {
            unsafe {
                EndPaint(self.0, &self.1);
            }
        }
    }
    let mut ps = zeroed();
    let dc = BeginPaint(hwnd, &mut ps);
    let _painting = Painting(hwnd, ps);
    if dc.is_null() {
        return;
    }
    FRAME.with(|cell| {
        let frame = cell.borrow();
        let Some(f) = frame.as_ref() else {
            return;
        };
        let mut client: RECT = zeroed();
        GetClientRect(hwnd, &mut client);
        let w = client.right - client.left;
        let h = client.bottom - client.top;
        if w <= 0 || h <= 0 || h != f.height || w != f.width {
            clear_painted();
            return;
        }
        let mut alpha_result = None;
        if GLASS_ACTIVE.get() {
            match renderer::glass(dc, w, h, f) {
                Ok(c) => alpha_result = Some(c),
                Err(e) => {
                    clear_painted();
                    let _ = writeln!(
                        io::stderr().lock(),
                        "dock alpha surface unavailable: {e}; switching to opaque"
                    );
                    if glass_off(hwnd, f.dark).is_err() {
                        PostMessageW(hwnd, STOP, 0, 0);
                        return;
                    }
                }
            }
        }
        let clipped = if let Some(c) = alpha_result {
            c
        } else {
            let brush = GetStockObject(DC_BRUSH) as HBRUSH;
            SetDCBrushColor(dc, f.palette.bg);
            FillRect(dc, &client, brush);
            draw_contents(dc, f, true)
        };
        // Publish targets only after a successful completed visual frame.
        PAINTED.set(f.tiles.iter().map(|v| v.hit).collect());
        let changed = TIPS.with(|t| {
            let mut t = t.borrow_mut();
            if *t == clipped {
                false
            } else {
                *t = clipped;
                true
            }
        });
        if changed {
            notify_tip_refresh(hwnd);
        }
    });
}
unsafe fn queue_click(h: HWND, button: Button, l: LPARAM) {
    let x = (l as u16) as i16 as i32;
    let y = ((l as usize >> 16) as u16) as i16 as i32;
    let inside = FRAME.with(|c| {
        c.borrow().as_ref().is_some_and(|f| {
            shell_platform::pixels::rounded_coverage(x, y, f.width, f.height, f.radius) > 0
        })
    });
    if !inside {
        return;
    }
    let hit = PAINTED.with(|p| {
        p.borrow()
            .iter()
            .find(|v| x >= v.left && x < v.right)
            .map(|v| v.target)
    });
    let Some(target) = hit else {
        return;
    };
    if target == Target::None {
        return;
    }
    let queued = HITS.with(|q| {
        let mut q = q.borrow_mut();
        if q.len() >= HIT_CAP {
            false
        } else {
            q.push_back((button, target));
            true
        }
    });
    if queued && PostMessageW(h, CLICK, 0, 0) == 0 {
        HITS.with(|q| {
            q.borrow_mut().pop_back();
        });
    }
}
unsafe extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| match m {
        WM_PAINT => {
            paint(h);
            0
        }
        WM_ERASEBKGND => 1,
        WM_CLOSE => {
            PostMessageW(h, STOP, 0, 0);
            0
        }
        WM_LBUTTONUP => {
            queue_click(h, Button::Left, l);
            0
        }
        WM_MBUTTONUP => {
            queue_click(h, Button::Middle, l);
            0
        }
        WM_RBUTTONUP => {
            queue_click(h, Button::Right, l);
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_MOUSEMOVE => {
            track_hover(h, l);
            0
        }
        WM_MOUSEHOVER => {
            if let Some(expected) = HOVER_TRACKED.replace(None) {
                HOVER_READY.set(Some(expected));
                PostMessageW(h, TIP_HOVER, 0, 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            TRACK_LEAVE.set(false);
            if HOVER_POINT.replace(None).is_some() {
                InvalidateRect(h, null(), 0);
            }
            HOVER_TRACKED.set(None);
            HOVER_READY.set(None);
            notify_tip_refresh(h);
            0
        }
        WM_SIZE => {
            clear_painted();
            0
        }
        WM_DWMCOMPOSITIONCHANGED => {
            PostMessageW(h, GLASS_OFF, 0, 0);
            0
        }
        WM_DISPLAYCHANGE => {
            PostMessageW(h, DISPLAY_CHANGE, 0, 0);
            0
        }
        WM_DPICHANGED | WM_SETTINGCHANGE => {
            PostMessageW(h, REPOSITION, 0, 0);
            0
        }
        CALLBACK if w == 1 => {
            PostMessageW(h, REPOSITION, 0, 0);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(h, m, w, l),
    }))
    .unwrap_or_else(|_| {
        PostMessageW(h, STOP, 0, 0);
        0
    })
}
struct OwnedWindow(HWND);
impl Drop for OwnedWindow {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.0, REFRESH);
            KillTimer(self.0, HEALTH);
            DestroyWindow(self.0);
        }
        FRAME.set(None);
        renderer::clear();
        GLASS_ACTIVE.set(false);
        TIPS.set(Vec::new());
        HOVER_POINT.set(None);
        TRACK_LEAVE.set(false);
        TIP_ACTIVE.set(None);
        HOVER_TRACKED.set(None);
        HOVER_READY.set(None);
        TIP_QUEUED.set(false);
        PAINTED.set(Vec::new());
        HITS.set(VecDeque::new());
    }
}
unsafe extern "system" fn reservation_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let owner = RESERVE_OWNER.get() as HWND;
    if m == CALLBACK && w == 1 && !owner.is_null() {
        PostMessageW(owner, REPOSITION, 0, 0);
        return 0;
    }
    if m == WM_DISPLAYCHANGE && !owner.is_null() {
        PostMessageW(owner, DISPLAY_CHANGE, 0, 0);
        return 0;
    }
    DefWindowProcW(h, m, w, l)
}
struct Reservation {
    hwnd: HWND,
    _class: Class,
}
impl Reservation {
    unsafe fn new(
        owner: HWND,
        inst: windows_sys::Win32::Foundation::HINSTANCE,
    ) -> io::Result<Self> {
        let class_name = wide("LiteShell.Reserve.v01");
        let mut wc: WNDCLASSW = zeroed();
        wc.hInstance = inst;
        wc.lpfnWndProc = Some(reservation_proc);
        wc.lpszClassName = class_name.as_ptr();
        if RegisterClassW(&wc) == 0 {
            return Err(io::Error::last_os_error());
        }
        let class = Class(class_name, inst);
        RESERVE_OWNER.set(owner as isize);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class.0.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if hwnd.is_null() {
            RESERVE_OWNER.set(0);
            return Err(io::Error::last_os_error());
        }
        // This HWND is never shown: it only negotiates the reservation; the
        // independently positioned visible dock has real compact hit bounds.
        Ok(Self {
            hwnd,
            _class: class,
        })
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        RESERVE_OWNER.set(0);
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}
struct Class(Vec<u16>, windows_sys::Win32::Foundation::HINSTANCE);
impl Drop for Class {
    fn drop(&mut self) {
        unsafe {
            UnregisterClassW(self.0.as_ptr(), self.1);
        }
    }
}
struct Font;
impl Font {
    fn set(&self, dpi: u32, density: Density) {
        unsafe {
            let h = -scale(font_height(density), dpi);
            let f = CreateFontW(
                h,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                ANTIALIASED_QUALITY as u32,
                0,
                wide("Segoe UI").as_ptr(),
            );
            let prev = FONT.replace(f as isize);
            if prev != 0 {
                DeleteObject(prev as HGDIOBJ);
            }
        }
    }
}
impl Drop for Font {
    fn drop(&mut self) {
        let f = FONT.replace(0);
        if f != 0 {
            unsafe {
                DeleteObject(f as HGDIOBJ);
            }
        }
    }
}

fn now(clock: ClockFormat) -> String {
    unsafe {
        let mut t = zeroed();
        GetLocalTime(&mut t);
        format_clock(
            clock, t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond,
        )
    }
}
fn dims(h: HWND) -> (i32, i32) {
    unsafe {
        let mut r = zeroed();
        GetClientRect(h, &mut r);
        (r.right - r.left, r.bottom - r.top)
    }
}
fn dpi(h: HWND) -> u32 {
    let d = unsafe { GetDpiForWindow(h) };
    if d == 0 {
        96
    } else {
        d
    }
}
fn scale(n: i32, d: u32) -> i32 {
    n * d.clamp(48, 768) as i32 / 96
}
fn scaled(d: u32, density: Density) -> i32 {
    dock::height(density, d)
}
fn refresh_windows(c: &mut Context, ui: &mut Ui) {
    c.state.windows = stable_windows(
        &c.state.windows,
        shell_platform::windows()
            .into_iter()
            .map(|w| WindowInfo {
                id: w.id,
                pid: w.pid,
                title: w.title,
            })
            .collect(),
    );
    ui.icons.retain_live(&c.state.windows);
    if ui
        .selection
        .is_some_and(|s| !c.state.windows.iter().any(|w| matches_window(w, s.id)))
    {
        ui.selection = None;
    }
}
#[derive(Clone, Copy)]
struct Selection {
    id: Identity,
    until: Instant,
}
#[cfg(feature = "status")]
struct StatusState {
    label: String,
    next: Instant,
}
#[cfg(feature = "status")]
impl StatusState {
    fn new() -> Self {
        Self {
            label: super::status::read_label(),
            next: Instant::now() + Duration::from_secs(15),
        }
    }
    fn refresh(&mut self) -> bool {
        if Instant::now() < self.next {
            return false;
        }
        self.next = Instant::now() + Duration::from_secs(15);
        let next = super::status::read_label();
        if next == self.label {
            false
        } else {
            self.label = next;
            true
        }
    }
}
struct Ui<'a> {
    pins: &'a [PinnedApp],
    palette: Colors,
    clock_format: ClockFormat,
    density: Density,
    layout: DockLayout,
    style: WindowStyle,
    dark: bool,
    quick_launch: bool,
    #[cfg(feature = "status")]
    status: Option<Box<StatusState>>,
    launcher_open: bool,
    launcher_page: usize,
    launcher_pages: usize,
    launcher_until: Option<Instant>,
    icons: IconCache,
    icons_pending: bool,
    page: usize,
    pages: usize,
    selection: Option<Selection>,
    notice: Option<(Instant, &'static str)>,
}
impl<'a> Ui<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        pins: &'a [PinnedApp],
        palette: Colors,
        clock_format: ClockFormat,
        density: Density,
        quick_launch: bool,
        status_enabled: bool,
        layout: DockLayout,
        style: WindowStyle,
        dark: bool,
    ) -> Self {
        #[cfg(not(feature = "status"))]
        let _ = status_enabled;
        Self {
            pins,
            palette,
            clock_format,
            density,
            layout,
            style,
            dark,
            quick_launch,
            #[cfg(feature = "status")]
            status: status_enabled.then(|| Box::new(StatusState::new())),
            launcher_open: false,
            launcher_page: 0,
            launcher_pages: 1,
            launcher_until: None,
            icons: IconCache::default(),
            icons_pending: false,
            page: 0,
            pages: 1,
            selection: None,
            notice: None,
        }
    }
    fn notice(&mut self, c: &mut Context, label: &'static str) {
        self.notice = Some((Instant::now() + Duration::from_secs(5), label));
        c.state.clock = label.into();
    }
    fn normalize(&mut self, c: &Context) {
        if self.selection.is_some_and(|s| {
            Instant::now() >= s.until || !c.state.windows.iter().any(|w| matches_window(w, s.id))
        }) {
            self.selection = None;
        }
        if !(self.quick_launch && (c.state.files_enabled || !self.pins.is_empty()))
            || self.launcher_until.is_some_and(|t| Instant::now() >= t)
        {
            self.launcher_open = false;
        }
        if !self.launcher_open {
            self.launcher_until = None;
        }
    }
    fn content(&self, c: &Context) -> Content {
        let launching = self.quick_launch && (c.state.files_enabled || !self.pins.is_empty());
        #[cfg(feature = "status")]
        let status = self.status.is_some();
        #[cfg(not(feature = "status"))]
        let status = false;
        Content {
            files: c.state.files_enabled,
            pins: if self.launcher_open || !launching {
                self.pins.len()
            } else {
                0
            },
            windows: if self.launcher_open {
                0
            } else {
                c.state.windows.len()
            },
            launcher: if self.launcher_open {
                LaunchSlot::Back
            } else if launching {
                LaunchSlot::Launch
            } else {
                LaunchSlot::None
            },
            clock: self.clock_format,
            density: self.density,
            style: self.style,
            status: status && !self.launcher_open,
        }
    }
    fn update(&mut self, h: HWND, c: &Context, edge: Edge, ab: Option<&AppBar>) -> io::Result<()> {
        self.normalize(c);
        let d = dpi(h);
        let bounds = area(ab)?;
        if ab.is_some() && bounds.3 - bounds.1 < reserve_height(self.layout, d, self.density) {
            return Err(fail("negotiated appbar area is smaller than the dock"));
        }
        let gap = effective_gap(self.layout, d, self.density, ab.is_some());
        let cap = (bounds.2 - bounds.0 - gap * 2).max(1);
        if self.selection.is_some() && menu(cap, d, self.density).is_none() {
            self.selection = None;
        }
        let width = dock::preferred_width(
            cap,
            d,
            self.content(c),
            self.layout,
            self.selection.is_some(),
        );
        let target = dock::geometry(
            bounds,
            width,
            scaled(d, self.density),
            gap,
            matches!(edge, Edge::Bottom),
        )
        .ok_or_else(|| fail("primary dock area too small"))?;
        unsafe {
            let mut current: RECT = zeroed();
            if GetWindowRect(h, &mut current) == 0
                || IsWindowVisible(h) == 0
                || (current.left, current.top, current.right, current.bottom) != target
            {
                // Coordinates and dimensions changed. No clicks can reference
                // old pixels while the new surface is being positioned/drawn.
                FRAME.set(None);
                clear_painted();
                notify_tip_refresh(h);
                if SetWindowPos(
                    h,
                    HWND_TOPMOST,
                    target.0,
                    target.1,
                    target.2 - target.0,
                    target.3 - target.1,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                apply_region(
                    h,
                    target.2 - target.0,
                    target.3 - target.1,
                    dock::rounding(self.layout, d),
                )?;
            }
        }
        self.frame(h, c);
        Ok(())
    }
    fn frame(&mut self, h: HWND, c: &Context) {
        let (w, height) = dims(h);
        let d = dpi(h);
        let mut selected = self
            .selection
            .and_then(|s| c.state.windows.iter().find(|w| matches_window(w, s.id)));
        let menu_slots = if selected.is_some() {
            menu(w, d, self.density)
        } else {
            None
        };
        if menu_slots.is_none() {
            self.selection = None;
            selected = None;
        }
        let (slots, pages): (Slots, usize) = if let Some(s) = menu_slots {
            (s, self.pages)
        } else {
            dock::arrange(
                w,
                d,
                self.content(c),
                if self.launcher_open {
                    self.launcher_page
                } else {
                    self.page
                },
            )
        };
        if self.launcher_open {
            self.launcher_page = self.launcher_page.min(pages.saturating_sub(1));
            self.launcher_pages = pages;
        } else {
            self.page = self.page.min(pages.saturating_sub(1));
            self.pages = pages;
        }
        let foreground = unsafe { GetForegroundWindow() } as isize;
        let mut budget = ICONS_PER_FRAME;
        let mut visible = 0;
        self.icons_pending = false;
        let mut tiles = Vec::new();
        let mut labels = if self.launcher_open {
            Vec::new()
        } else {
            BarModule.render(&c.state).labels
        };
        for (left, right, kind) in slots {
            let mut icon = None;
            let mut active = false;
            let (target, label) = match kind {
                Item::Files => (Target::Files, "Files".into()),
                Item::Launcher => (
                    Target::LaunchMenu,
                    if self.launcher_open { "Back" } else { "Quick" }.into(),
                ),
                Item::Pin(i) => {
                    let Some(pin) = self.pins.get(i) else {
                        continue;
                    };
                    (Target::Pin(i), pin.label.clone())
                }
                Item::Window(i) => {
                    let Some(w) = c.state.windows.get(i) else {
                        continue;
                    };
                    let id = Identity::from(w);
                    if visible < VISIBLE_ICON_CAP {
                        icon = self.icons.get(id, &mut budget, &mut self.icons_pending);
                        visible += 1;
                    }
                    active = w.id == foreground;
                    (
                        Target::Window(id),
                        labels.get_mut(i).map(std::mem::take).unwrap_or_default(),
                    )
                }
                Item::Next => (Target::More, ">".into()),
                Item::Clock => (Target::None, c.state.clock.clone()),
                #[cfg(feature = "status")]
                Item::Status => (
                    Target::None,
                    self.status
                        .as_ref()
                        .map(|v| v.label.clone())
                        .unwrap_or_default(),
                ),
                Item::Close => (Target::Exit, "Exit".into()),
                Item::MenuTarget => (
                    Target::None,
                    selected
                        .map(|w| format!("Window: {}", w.title))
                        .unwrap_or_default(),
                ),
                Item::Cancel => (Target::Cancel, "Cancel".into()),
                Item::Restore | Item::Minimize | Item::CloseWindow => {
                    let Some(w) = selected else {
                        continue;
                    };
                    let (action, text) = match kind {
                        Item::Restore => (WindowAction::Restore, "Restore"),
                        Item::Minimize => (WindowAction::Minimize, "Minimize"),
                        _ => (WindowAction::Close, "Close app"),
                    };
                    (
                        Target::WindowCommand(Identity::from(w), action),
                        text.into(),
                    )
                }
            };
            tiles.push(Tile {
                hit: HitBox {
                    left,
                    right,
                    target,
                },
                icon,
                kind,
                label,
                active,
            });
        }
        FRAME.set(Some(Frame {
            tiles,
            palette: self.palette,
            width: w,
            height,
            dpi: d,
            radius: dock::rounding(self.layout, d),
            dark: self.dark,
            style: self.style,
        }));
        unsafe {
            InvalidateRect(h, null(), 0);
        }
    }
}
fn files(theme: Theme, glass: bool) -> io::Result<()> {
    // Exact sibling executable only; no PATH lookup or invoked shell.
    // Singleton detection/focus belongs to FM, so an arbitrary matching window
    // class cannot be treated as the sibling process by the bar.
    let exe = std::env::current_exe()?;
    let fm = exe
        .parent()
        .ok_or_else(|| fail("No executable directory"))?
        .join("lite-fm.exe");
    Command::new(fm)
        .arg("--theme")
        .arg(if matches!(theme, Theme::Light) {
            "light"
        } else {
            "dark"
        })
        .arg(if glass && !matches!(theme, Theme::Contrast) {
            "--glass"
        } else {
            "--no-glass"
        })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}
fn work_area() -> io::Result<(i32, i32, i32, i32)> {
    unsafe {
        // Read only primary work area. Try mode never reserves pixels, hides
        // taskbars, or calls SPI_SETWORKAREA.
        let mut work: RECT = zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut RECT as *mut _, 0) == 0 {
            return Err(io::Error::last_os_error());
        }
        // Read the primary tray rectangle too, for a visible auto-hidden or
        // otherwise non-reserving native taskbar. This only limits our overlay.
        let tray = FindWindowW(wide("Shell_TrayWnd").as_ptr(), null());
        let mut t: RECT = zeroed();
        if !tray.is_null()
            && IsWindowVisible(tray) != 0
            && GetWindowRect(tray, &mut t) != 0
            && t.left < work.right
            && t.right > work.left
            && t.top < work.bottom
            && t.bottom > work.top
        {
            if t.right - t.left >= t.bottom - t.top {
                if t.top <= work.top {
                    work.top = work.top.max(t.bottom);
                } else if t.bottom >= work.bottom {
                    work.bottom = work.bottom.min(t.top);
                }
            } else if t.left <= work.left {
                work.left = work.left.max(t.right);
            } else if t.right >= work.right {
                work.right = work.right.min(t.left);
            }
        }
        if work.right <= work.left || work.bottom <= work.top {
            return Err(fail("primary work area too small"));
        }
        Ok((work.left, work.top, work.right, work.bottom))
    }
}
fn area(ab: Option<&AppBar>) -> io::Result<(i32, i32, i32, i32)> {
    if let Some(ab) = ab {
        ab.bounds()
            .ok_or_else(|| fail("appbar did not provide reserved bounds"))
    } else {
        work_area()
    }
}
fn effective_gap(layout: DockLayout, dpi: u32, density: Density, reserved: bool) -> i32 {
    let margin = dock::margin(layout, dpi);
    if reserved {
        margin.min((256 - scaled(dpi, density)) / 2)
    } else {
        margin
    }
}
fn reserve_height(layout: DockLayout, dpi: u32, density: Density) -> i32 {
    (scaled(dpi, density) + 2 * effective_gap(layout, dpi, density, true)).clamp(1, 256)
}
#[allow(clippy::too_many_arguments)] // explicit startup options, no hidden global config
pub fn run(
    files_enabled: bool,
    replace: bool,
    instance: &Instance,
    theme: Theme,
    hide_secondary: bool,
    edge: Edge,
    pins: &[PinnedApp],
    clock_format: ClockFormat,
    density: Density,
    quick_launch: bool,
    status_enabled: bool,
    glass: bool,
    layout: DockLayout,
    window_style: WindowStyle,
) -> io::Result<()> {
    let mut module = BarModule;
    let mut c = Context::default();
    c.state.files_enabled = files_enabled;
    c.state.clock = now(clock_format);
    module
        .init(&mut c)
        .map_err(|e| io::Error::other(e.to_string()))?;
    let result = unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(5) {
                return Err(e);
            }
        }
        let inst = GetModuleHandleW(null());
        if inst.is_null() {
            return Err(io::Error::last_os_error());
        }
        let name = wide("LiteShell.Bar.v01");
        let mut wc: WNDCLASSW = zeroed();
        wc.hInstance = inst;
        wc.lpszClassName = name.as_ptr();
        wc.lpfnWndProc = Some(proc_);
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        if RegisterClassW(&wc) == 0 {
            return Err(io::Error::last_os_error());
        }
        let class = Class(name, inst);
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class.0.as_ptr(),
            wide("LiteShell").as_ptr(),
            WS_POPUP,
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN),
            scaled(96, density),
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _window = OwnedWindow(h);
        let dark = !matches!(theme, Theme::Light);
        match configure_glass(
            h as isize,
            glass && !matches!(theme, Theme::Contrast),
            dark,
            GlassKind::Dock,
        ) {
            GlassMode::PerPixel => GLASS_ACTIVE.set(true),
            GlassMode::ResetFailed => return Err(fail("glass redirection could not be reset")),
            _ => GLASS_ACTIVE.set(false),
        }
        let font = Font;
        font.set(dpi(h), density);
        let hooks = WindowEvents::install(h as isize)?;
        let mut ui = Ui::new(
            pins,
            colors(theme),
            clock_format,
            density,
            quick_launch,
            status_enabled,
            layout,
            window_style,
            dark,
        );
        let mut tips = Tips::default();
        refresh_windows(&mut c, &mut ui);
        if !replace {
            ui.update(h, &c, edge, None)?;
        }
        if SetTimer(h, HEALTH, 1000, None) == 0 {
            return Err(io::Error::last_os_error());
        }
        // Arm taskbar restoration prior to reserving work area, and always
        // drop AppBar registration before explicitly restoring native taskbars.
        let guard = if replace {
            Some(Replacement::arm(hide_secondary)?)
        } else {
            None
        };
        let reservation = if replace {
            Some(Reservation::new(h, inst)?)
        } else {
            None
        };
        let bottom = matches!(edge, Edge::Bottom);
        let mut current_dpi = dpi(h);
        let mut height = reserve_height(layout, current_dpi, density);
        let mut ab = None;
        let result = (|| -> io::Result<()> {
            if guard.as_ref().is_some_and(|g| !g.healthy()) {
                return Err(fail("replacement topology changed before reservation"));
            }
            if replace {
                let reserve = reservation
                    .as_ref()
                    .ok_or_else(|| fail("missing reservation window"))?;
                ab = Some(AppBar::register(
                    reserve.hwnd as isize,
                    height,
                    CALLBACK,
                    bottom,
                )?);
                ui.update(h, &c, edge, ab.as_ref())?;
            }
            let mut msg = zeroed();
            loop {
                let r = GetMessageW(&mut msg, null_mut(), 0, 0);
                if r == -1 {
                    return Err(io::Error::last_os_error());
                }
                if r == 0 {
                    break;
                }
                if msg.hwnd == h {
                    match msg.message {
                        STOP => break,
                        CHANGE => {
                            if SetTimer(h, REFRESH, 65, None) == 0 {
                                return Err(io::Error::last_os_error());
                            }
                            continue;
                        }
                        WM_TIMER if msg.wParam == REFRESH => {
                            KillTimer(h, REFRESH);
                            hooks.acknowledge();
                            refresh_windows(&mut c, &mut ui);
                            ui.update(h, &c, edge, ab.as_ref())?;
                            continue;
                        }
                        WM_TIMER if msg.wParam == HEALTH => {
                            if instance.stop_requested() {
                                break;
                            }
                            if guard.as_ref().is_some_and(|g| !g.healthy()) {
                                return Err(fail("watchdog stopped; closing replacement"));
                            }
                            let t = if let Some((_, label)) =
                                ui.notice.filter(|(until, _)| Instant::now() < *until)
                            {
                                label.to_string()
                            } else {
                                ui.notice = None;
                                now(clock_format)
                            };
                            let expired = ui.selection.is_some_and(|s| Instant::now() >= s.until);
                            if expired {
                                ui.selection = None;
                            }
                            let launcher_expired = ui.launcher_open
                                && ui.launcher_until.is_some_and(|t| Instant::now() >= t);
                            if launcher_expired {
                                ui.launcher_open = false;
                                ui.launcher_until = None;
                            }
                            #[cfg(feature = "status")]
                            let status_changed =
                                ui.status.as_mut().is_some_and(|status| status.refresh());
                            #[cfg(not(feature = "status"))]
                            let status_changed = false;
                            if expired
                                || launcher_expired
                                || ui.icons_pending
                                || c.state.clock != t
                                || status_changed
                            {
                                c.state.clock = t;
                                ui.update(h, &c, edge, ab.as_ref())?;
                            }
                            module
                                .on_event(&Event::Tick, &mut c)
                                .map_err(|e| io::Error::other(e.to_string()))?;
                            continue;
                        }
                        TIP_HOVER => {
                            if let Some(expected) = HOVER_READY.replace(None) {
                                tips.show(h, expected);
                            }
                            continue;
                        }
                        TIP_REFRESH => {
                            TIP_QUEUED.set(false);
                            tips.sync(h);
                            continue;
                        }
                        GLASS_OFF => {
                            glass_off(h, dark)?;
                            ui.update(h, &c, edge, ab.as_ref())?;
                            continue;
                        }
                        REPOSITION | DISPLAY_CHANGE => {
                            // Never try to renegotiate a replacement across a
                            // display change. Honor the independent watchdog,
                            // drop AppBar first, and restore native taskbars.
                            if replace
                                && (msg.message == DISPLAY_CHANGE
                                    || guard.as_ref().is_some_and(|g| !g.healthy()))
                            {
                                return Err(fail("display changed: replacement stopped; restart to apply topology"));
                            }
                            tips.hide();
                            let d = dpi(h);
                            if current_dpi != d {
                                current_dpi = d;
                                font.set(d, density);
                            }
                            let new_h = reserve_height(layout, d, density);
                            if height != new_h {
                                height = new_h;
                                if replace {
                                    drop(ab.take());
                                    let reserve = reservation
                                        .as_ref()
                                        .ok_or_else(|| fail("missing reservation window"))?;
                                    ab = Some(AppBar::register(
                                        reserve.hwnd as isize,
                                        height,
                                        CALLBACK,
                                        bottom,
                                    )?);
                                }
                            }
                            if let Some(a) = ab.as_ref() {
                                a.reposition()?;
                            }
                            ui.update(h, &c, edge, ab.as_ref())?;
                            continue;
                        }
                        CLICK => {
                            tips.hide();
                            let Some((button, target)) = HITS.with(|q| q.borrow_mut().pop_front())
                            else {
                                continue;
                            };
                            let mut index = None;
                            let mut id_snapshot = None;
                            let mut refresh_after_action = false;
                            match (button, target) {
                                (Button::Left, Target::Exit) => index = Some(1),
                                (Button::Left, Target::Files) => {
                                    ui.launcher_open = false;
                                    index = Some(0);
                                }
                                (Button::Left, Target::LaunchMenu) => {
                                    if ui.quick_launch
                                        && (c.state.files_enabled || !ui.pins.is_empty())
                                    {
                                        ui.launcher_open = !ui.launcher_open;
                                        ui.launcher_page = 0;
                                        ui.selection = None;
                                        ui.launcher_until = ui
                                            .launcher_open
                                            .then(|| Instant::now() + Duration::from_secs(12));
                                    }
                                }
                                (Button::Left, Target::More) => {
                                    if ui.launcher_open {
                                        ui.launcher_page =
                                            (ui.launcher_page + 1) % ui.launcher_pages.max(1);
                                        ui.launcher_until =
                                            Some(Instant::now() + Duration::from_secs(12));
                                    } else {
                                        ui.page = (ui.page + 1) % ui.pages.max(1);
                                    }
                                }
                                (Button::Left, Target::Pin(i)) => {
                                    ui.launcher_open = false;
                                    if let Some(p) = ui.pins.get(i) {
                                        if let Err(e) =
                                            shell_platform::launch_pinned(&p.path, &p.args)
                                        {
                                            eprintln!("pinned launch failed: {e}");
                                            ui.notice(&mut c, "App err");
                                        }
                                    }
                                }
                                (Button::Left, Target::Window(id)) => {
                                    if let Some(j) =
                                        c.state.windows.iter().position(|w| matches_window(w, id))
                                    {
                                        index = Some(j + 2);
                                        id_snapshot = Some(id);
                                    }
                                }
                                (Button::Middle, Target::Window(id)) => {
                                    refresh_after_action = true;
                                    if let Err(e) = shell_platform::window_action(
                                        id.id,
                                        id.pid,
                                        WindowAction::Minimize,
                                    ) {
                                        eprintln!("window minimize: {e}");
                                        ui.notice(&mut c, "Win err");
                                    }
                                }
                                (Button::Right, Target::Window(id)) => {
                                    if c.state.windows.iter().any(|w| matches_window(w, id)) {
                                        let bounds = area(ab.as_ref())?;
                                        let width = (bounds.2
                                            - bounds.0
                                            - 2 * effective_gap(
                                                layout,
                                                dpi(h),
                                                density,
                                                ab.is_some(),
                                            ))
                                        .max(1);
                                        if menu(width, dpi(h), density).is_some() {
                                            ui.launcher_open = false;
                                            ui.selection = Some(Selection {
                                                id,
                                                until: Instant::now() + Duration::from_secs(8),
                                            });
                                        } else {
                                            ui.notice(&mut c, "Narrow");
                                        }
                                    }
                                }
                                (Button::Left, Target::Cancel) => ui.selection = None,
                                (Button::Left, Target::WindowCommand(id, action)) => {
                                    // Only a still-live strip for this exact painted target
                                    // can request a close, minimize or restore operation.
                                    let live = ui
                                        .selection
                                        .take()
                                        .is_some_and(|s| s.id == id && Instant::now() < s.until);
                                    if live && c.state.windows.iter().any(|w| matches_window(w, id))
                                    {
                                        refresh_after_action = true;
                                        if let Err(e) =
                                            shell_platform::window_action(id.id, id.pid, action)
                                        {
                                            eprintln!("window action: {e}");
                                            ui.notice(&mut c, "Win err");
                                        }
                                    }
                                }
                                _ => {}
                            }
                            if let Some(i) = index {
                                module
                                    .on_event(&Event::Click(i), &mut c)
                                    .map_err(|e| io::Error::other(e.to_string()))?;
                            }
                            let mut stop = false;
                            while let Some(a) = c.bus.pop() {
                                match a {
                                    Action::Quit => stop = true,
                                    Action::OpenFiles => {
                                        if let Err(e) = files(theme, glass) {
                                            eprintln!("Files could not open: {e}");
                                            ui.notice(&mut c, "Files err");
                                        }
                                    }
                                    Action::ToggleWindow(i) => {
                                        if let Some(id) = id_snapshot.filter(|id| id.id == i) {
                                            refresh_after_action = true;
                                            if let Err(e) = shell_platform::window_action(
                                                id.id,
                                                id.pid,
                                                WindowAction::Toggle,
                                            ) {
                                                eprintln!("window switch: {e}");
                                                ui.notice(&mut c, "Win err");
                                            }
                                        }
                                    }
                                }
                            }
                            if stop {
                                break;
                            }
                            if refresh_after_action && SetTimer(h, REFRESH, 65, None) == 0 {
                                return Err(io::Error::last_os_error());
                            }
                            ui.update(h, &c, edge, ab.as_ref())?;
                            continue;
                        }
                        _ => {}
                    }
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            Ok(())
        })();
        tips.hide();
        ShowWindow(h, SW_HIDE);
        drop(ab.take());
        drop(reservation);
        let restore = if let Some(g) = guard {
            g.finish()
        } else {
            Ok(())
        };
        match (result, restore) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(e), Ok(())) | (Ok(()), Err(e)) => Err(e),
            (Err(e), Err(r)) => Err(io::Error::other(format!("{e}; taskbar restoration: {r}"))),
        }
    };
    module.shutdown(&mut c);
    result
}
