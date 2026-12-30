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
    configure_glass, GlassKind, GlassMode, Instance, Replacement, WindowAction, WindowEvents,
    WINDOWS_CHANGED as CHANGE,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::OsString,
    io,
    io::Write as _,
    mem::{size_of, zeroed},
    os::windows::ffi::{OsStrExt, OsStringExt},
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
    rc::Rc,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    Storage::FileSystem::GetDriveTypeW,
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemInformation::GetLocalTime,
        Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    },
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
        Shell::ExtractIconExW,
        WindowsAndMessaging::*,
    },
};

#[path = "renderer.rs"]
mod renderer;

const CLICK: u32 = WM_APP + 52;
const REPOSITION: u32 = WM_APP + 53;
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
    danger: u32,
    active_marker: u32,
    hover: u32,
    pin_marker: u32,
}
fn colors(t: Theme) -> Colors {
    match t {
        Theme::Dark => Colors {
            bg: dock::panel_color(true),
            text: 0xfcfaf6,
            muted: 0xfbf4ef,
            focus: 0x6c4b34,

            danger: 0x2e2a70,
            active_marker: 0xffcd60,
            hover: 0x3f3129,
            pin_marker: 0xd8b689,
        },
        Theme::Light => Colors {
            bg: dock::panel_color(false),
            text: 0x291c14,
            muted: 0x443326,
            focus: 0xffe5d0,

            danger: 0xe1dfff,
            active_marker: 0xffcd60,
            hover: 0xf7ebe1,
            pin_marker: 0x426548,
        },
        Theme::Contrast => Colors {
            bg: 0x000000,
            text: 0xffffff,
            muted: 0xf0f0f0,
            focus: 0x383838,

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
fn live_identity(id: Identity) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(id.id as HWND, &mut pid) != 0 && pid == id.pid }
}
struct QueryHandle(HANDLE);
impl Drop for QueryHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
fn process_exe(id: Identity) -> Option<PathBuf> {
    if !live_identity(id) {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id.pid) };
    if handle.is_null() {
        return None;
    }
    let handle = QueryHandle(handle);
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(handle.0, 0, path.as_mut_ptr(), &mut len) } == 0
        || len == 0
        || len as usize >= path.len()
        || !live_identity(id)
    {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&path[..len as usize])))
}
fn verified_icon_path(path: &Path) -> bool {
    // Shared strict ordinary path and reparse-ancestor checks; additionally
    // reject removable/optical/network media before extracting any icon.
    let Some(name) = path.to_str() else {
        return false;
    };
    let b = name.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
        return false;
    }
    let root = [b[0].to_ascii_uppercase() as u16, 58, 92, 0];
    (unsafe { GetDriveTypeW(root.as_ptr()) == 3 })
        && shell_platform::verified_local_exe(path).is_ok()
}
fn exe_icon(path: &Path, id: Option<Identity>) -> Option<Rc<OwnedIcon>> {
    if !verified_icon_path(path) || id.is_some_and(|v| !live_identity(v)) {
        return None;
    }
    let encoded: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut large: HICON = null_mut();
        let mut small: HICON = null_mut();
        let count = ExtractIconExW(encoded.as_ptr(), 0, &mut large, &mut small, 1);
        let chosen = if count > 0 && count != u32::MAX && id.is_none_or(live_identity) {
            if !large.is_null() {
                large
            } else {
                small
            }
        } else {
            null_mut()
        };
        if !large.is_null() && large != chosen {
            DestroyIcon(large);
        }
        if !small.is_null() && small != chosen && small != large {
            DestroyIcon(small);
        }
        if chosen.is_null() {
            None
        } else {
            Some(Rc::new(OwnedIcon(chosen)))
        }
    }
}
enum IconResult {
    Ready(Option<Rc<OwnedIcon>>),
    Deferred,
}
fn icon_for(id: Identity, extractions: &mut usize) -> IconResult {
    let hwnd = id.id as HWND;
    unsafe {
        if !live_identity(id) {
            return IconResult::Ready(None);
        }
        let mut raw = 0usize;
        // At most two bounded 8ms WM_GETICON attempts; no cross-process hooks.
        for kind in [ICON_SMALL, ICON_SMALL2] {
            if !live_identity(id) {
                return IconResult::Ready(None);
            }
            if SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                kind as usize,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                8,
                &mut raw,
            ) != 0
                && raw != 0
            {
                break;
            }
            raw = 0;
        }
        if raw == 0 && live_identity(id) {
            raw = GetClassLongPtrW(hwnd, GCLP_HICONSM) as usize;
        }
        if raw == 0 && live_identity(id) {
            raw = GetClassLongPtrW(hwnd, GCLP_HICON) as usize;
        }
        if raw != 0 && live_identity(id) {
            let owned = CopyIcon(raw as HICON);
            if !owned.is_null() {
                if live_identity(id) {
                    return IconResult::Ready(Some(Rc::new(OwnedIcon(owned))));
                }
                DestroyIcon(owned);
                return IconResult::Ready(None);
            }
        }
        if !live_identity(id) {
            return IconResult::Ready(None);
        }
        if *extractions == 0 {
            return IconResult::Deferred;
        }
        *extractions -= 1;
        IconResult::Ready(process_exe(id).and_then(|p| exe_icon(&p, Some(id))))
    }
}
#[derive(Default)]
struct IconCache {
    entries: VecDeque<(Identity, Option<Rc<OwnedIcon>>)>,
    pins: VecDeque<(usize, Option<Rc<OwnedIcon>>)>,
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
        extractions: &mut usize,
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
        let icon = match icon_for(id, extractions) {
            IconResult::Ready(icon) => icon,
            IconResult::Deferred => {
                *pending = true;
                return None;
            }
        };
        if self.entries.len() >= ICON_CAP {
            self.entries.pop_front();
        }
        self.entries.push_back((id, icon.clone()));
        icon
    }
    fn pin(
        &mut self,
        i: usize,
        path: &Path,
        extractions: &mut usize,
        pending: &mut bool,
    ) -> Option<Rc<OwnedIcon>> {
        if let Some(entry) = self.pins.iter().find(|v| v.0 == i) {
            return entry.1.clone();
        }
        if *extractions == 0 {
            *pending = true;
            return None;
        }
        *extractions -= 1;
        let icon = exe_icon(path, None);
        if self.pins.len() >= 32 {
            self.pins.pop_front();
        }
        self.pins.push_back((i, icon.clone()));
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
    #[cfg(feature = "status")]
    Status,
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
    #[cfg(feature = "status")]
    status: Option<super::status::Reading>,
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
    clock_format: ClockFormat,
}
/// Only visible, actually ellipsized window labels become native tooltip tools.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TipCandidate {
    left: i32,
    right: i32,
    height: i32,
    target: Target,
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
    fn show(&mut self, parent: HWND, expected: Target) {
        if self.disabled {
            return;
        }
        let Some((candidate, point)) = candidate_at_cursor(parent) else {
            self.hide();
            return;
        };
        if candidate.target != expected {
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
                TIP_ACTIVE.set(Some(candidate.target));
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
            .map(|c| c.target)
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
    static TIPS:RefCell<Vec<TipCandidate>>=const {RefCell::new(Vec::new())};
    static HOVER_POINT:Cell<Option<(i32,i32)>>=const {Cell::new(None)};
    static TRACK_LEAVE:Cell<bool>=const {Cell::new(false)};
    static TIP_ACTIVE:Cell<Option<Target>>=const {Cell::new(None)};
    static HOVER_TRACKED:Cell<Option<Target>>=const {Cell::new(None)};
    static HOVER_READY:Cell<Option<Target>>=const {Cell::new(None)};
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
#[derive(Clone, Copy)]
struct GlassLayer {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
    radius: i32,
    color: u32,
    alpha: u8,
}
fn tile_hovered(frame: &Frame, t: &Tile) -> bool {
    t.hit.target != Target::None
        && HOVER_POINT
            .get()
            .is_some_and(|(x, y)| x >= t.hit.left && x < t.hit.right && y >= 0 && y < frame.height)
}
fn glass_layers(frame: &Frame) -> Vec<GlassLayer> {
    let pad = scale(5, frame.dpi).max(1).min(frame.height / 3);
    let mut layers = Vec::new();
    for t in &frame.tiles {
        let hovered = tile_hovered(frame, t);
        let alpha = dock::pill_alpha(t.active, hovered); // ~.12 and ~.08
        if alpha == 0 {
            continue;
        }
        let color = if hovered && matches!(t.kind, Item::Close | Item::CloseWindow) {
            0x5040ff
        } else if frame.dark {
            0xffffff
        } else {
            0x172535
        };
        layers.push(GlassLayer {
            left: t.hit.left,
            right: t.hit.right,
            top: pad,
            bottom: frame.height - pad,
            radius: scale(11, frame.dpi).max(1),
            color,
            alpha,
        });
    }
    layers.sort_by_key(|v| v.left);
    layers
}
#[derive(Clone, Copy)]
enum Glyph {
    Grid,
    Back,
    Folder,
    Exit,
    Next,
    Window,
}
/// Native DPI-scaled outline strokes. They are selected only while drawing
/// an individual glyph and restored before these owned pens are deleted.
struct StrokePens {
    main: HPEN,
    muted: HPEN,
    main_color: u32,
}
impl StrokePens {
    unsafe fn new(dpi: u32, main: u32, muted: u32) -> Self {
        let width = scale(1, dpi).clamp(1, 3);
        Self {
            main: CreatePen(PS_SOLID, width, main),
            muted: CreatePen(PS_SOLID, width, muted),
            main_color: main,
        }
    }
    unsafe fn select(&self, dc: HDC, color: u32) -> HGDIOBJ {
        let pen = if color == self.main_color {
            self.main
        } else {
            self.muted
        };
        let pen = if pen.is_null() {
            GetStockObject(DC_PEN)
        } else {
            pen as HGDIOBJ
        };
        let old = SelectObject(dc, pen);
        SetDCPenColor(dc, color);
        old
    }
}
impl Drop for StrokePens {
    fn drop(&mut self) {
        unsafe {
            if !self.main.is_null() {
                DeleteObject(self.main as HGDIOBJ);
            }
            if !self.muted.is_null() && self.muted != self.main {
                DeleteObject(self.muted as HGDIOBJ);
            }
        }
    }
}
unsafe fn glyph(dc: HDC, rect: &RECT, glyph: Glyph, color: u32, dpi: u32, pens: &StrokePens) {
    let max_px = scale(19, dpi)
        .min(rect.right - rect.left - 2)
        .min(rect.bottom - rect.top - 2);
    if max_px < 5 {
        return;
    }
    let x = rect.left + (rect.right - rect.left - max_px) / 2;
    let y = rect.top + (rect.bottom - rect.top - max_px) / 2;
    let k = |n: i32| n * max_px / 20;
    let px = |a| x + k(a);
    let py = |b| y + k(b);
    let line = |points: &[(i32, i32)]| {
        // All glyphs have at most eight points; keep the scratch on stack.
        let mut v: [POINT; 8] = zeroed();
        for (out, (a, b)) in v.iter_mut().zip(points.iter().copied()) {
            *out = POINT { x: px(a), y: py(b) };
        }
        Polyline(dc, v.as_ptr(), points.len().min(v.len()) as i32);
    };
    let old_pen = pens.select(dc, color);
    let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    SetDCPenColor(dc, color);
    match glyph {
        Glyph::Grid => {
            for yy in [2, 11] {
                for xx in [2, 11] {
                    RoundRect(
                        dc,
                        px(xx),
                        py(yy),
                        px(xx + 7),
                        py(yy + 7),
                        k(2).max(1),
                        k(2).max(1),
                    );
                }
            }
        }
        Glyph::Back => {
            line(&[(16, 10), (3, 10), (9, 4)]);
            line(&[(3, 10), (9, 16)]);
        }
        Glyph::Folder => {
            line(&[(2, 5), (8, 5), (11, 8), (18, 8), (18, 17), (2, 17), (2, 5)]);
            line(&[(2, 9), (18, 9)]);
        }
        Glyph::Exit => {
            line(&[(10, 3), (3, 3), (3, 17), (10, 17)]);
            line(&[(8, 10), (18, 10), (14, 6)]);
            line(&[(18, 10), (14, 14)]);
        }
        Glyph::Next => line(&[(7, 4), (13, 10), (7, 16)]),
        Glyph::Window => {
            RoundRect(dc, px(2), py(3), px(18), py(17), k(3).max(1), k(3).max(1));
            line(&[(2, 7), (18, 7)]);
            line(&[(5, 5), (7, 5)]);
        }
    }
    if !old_brush.is_null() {
        SelectObject(dc, old_brush);
    }
    if !old_pen.is_null() {
        SelectObject(dc, old_pen);
    }
}
unsafe fn centered_text(dc: HDC, mut r: RECT, text: &str) {
    if r.right <= r.left || r.bottom <= r.top {
        return;
    }
    let text = wide(text);
    DrawTextW(
        dc,
        text.as_ptr(),
        (text.len() - 1) as i32,
        &mut r,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
}
fn add_tip(tips: &mut Vec<TipCandidate>, f: &Frame, t: &Tile, enabled: bool) {
    if enabled && tips.len() < TIP_CAP && !t.label.is_empty() {
        tips.push(TipCandidate {
            left: t.hit.left,
            right: t.hit.right,
            height: f.height,
            target: t.hit.target,
            label: t.label.clone(),
        });
    }
}
#[cfg(feature = "status")]
unsafe fn status_glyph(
    dc: HDC,
    rect: RECT,
    value: super::status::Reading,
    color: u32,
    dpi: u32,
    pens: &StrokePens,
) {
    use super::status::Battery;
    let mut battery = rect;
    let split = rect.left + (rect.right - rect.left) * 46 / 100;
    battery.right = split;
    let w = scale(17, dpi)
        .min((battery.right - battery.left) / 2)
        .max(1);
    let h = scale(10, dpi).min(battery.bottom - battery.top).max(1);
    let x = battery.left + scale(3, dpi).max(0);
    let y = battery.top + (battery.bottom - battery.top - h) / 2;
    if w >= 7 && h >= 5 {
        let prev_b = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let prev_p = pens.select(dc, color);
        SetDCPenColor(dc, color);
        if value.battery == Battery::Absent {
            // Outline plug, not a fictional charging battery.
            let a = [
                POINT {
                    x: x + 2,
                    y: y + h / 2,
                },
                POINT {
                    x: x + w - 2,
                    y: y + h / 2,
                },
                POINT {
                    x: x + w - 2,
                    y: y + h - 1,
                },
            ];
            Polyline(dc, a.as_ptr(), a.len() as i32);
            let b = [
                POINT { x: x + 4, y },
                POINT {
                    x: x + 4,
                    y: y + h / 2,
                },
                POINT {
                    x: x + w - 5,
                    y: y + h / 2,
                },
                POINT { x: x + w - 5, y },
            ];
            Polyline(dc, b.as_ptr(), b.len() as i32);
        } else {
            Rectangle(dc, x, y, x + w - 2, y + h);
            MoveToEx(dc, x + w - 1, y + h / 3, null_mut());
            LineTo(dc, x + w - 1, y + h - h / 3);
        }
        if !prev_p.is_null() {
            SelectObject(dc, prev_p);
        }
        if !prev_b.is_null() {
            SelectObject(dc, prev_b);
        }
        if let Battery::Level(n) = value.battery {
            let inset = scale(2, dpi).clamp(2, 4);
            let fill = (w - 2 * inset - 1).max(0) * i32::from(n) / 100;
            if fill > 0 {
                let r = RECT {
                    left: x + inset,
                    top: y + inset,
                    right: x + inset + fill,
                    bottom: y + h - inset,
                };
                pill(dc, &r, color, 1);
            }
        }
    }
    battery.left = x + w + scale(3, dpi);
    centered_text(dc, battery, &value.battery_label());
    let memory = RECT {
        left: split,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    centered_text(dc, memory, &value.ram_label());
}
/// Raster only content for glass: tile backgrounds are translucent CPU
/// compositing layers. The direct GDI opaque fallback uses readable solid pills.
unsafe fn draw_contents(
    dc: HDC,
    f: &Frame,
    collect_tips: bool,
    glass_content: bool,
) -> Vec<TipCandidate> {
    let font = FONT.get();
    let font = if font == 0 {
        GetStockObject(DEFAULT_GUI_FONT)
    } else {
        font as HGDIOBJ
    };
    let prev = SelectObject(dc, font);
    let bg = SetBkMode(dc, TRANSPARENT as i32);
    let mut tips = Vec::new();
    let pens = StrokePens::new(f.dpi, f.palette.text, f.palette.muted);
    let margin = scale(7, f.dpi).max(1);
    let pad = scale(5, f.dpi).min(f.height / 3).max(1);
    for t in &f.tiles {
        let mut rect = RECT {
            left: t.hit.left,
            top: pad,
            right: t.hit.right,
            bottom: f.height - pad,
        };
        let hovered = tile_hovered(f, t);
        if !glass_content {
            let fill = if hovered && matches!(t.kind, Item::Close | Item::CloseWindow) {
                Some(f.palette.danger)
            } else if hovered {
                Some(f.palette.hover)
            } else if t.active {
                Some(f.palette.focus)
            } else {
                None
            };
            if let Some(c) = fill {
                pill(dc, &rect, c, scale(11, f.dpi));
            }
        }
        if matches!(t.kind, Item::Window(_)) {
            let w = if t.active {
                scale(16, f.dpi)
            } else {
                scale(3, f.dpi)
            }
            .clamp(1, (rect.right - rect.left).max(1));
            let x = rect.left + (rect.right - rect.left - w) / 2;
            let h = scale(3, f.dpi).max(1);
            let line = RECT {
                left: x,
                top: (f.height - h - 2).max(0),
                right: x + w,
                bottom: f.height - 2,
            };
            pill(
                dc,
                &line,
                if t.active {
                    f.palette.active_marker
                } else {
                    f.palette.muted
                },
                h,
            );
        }
        if matches!(t.kind, Item::Pin(_)) {
            let w = scale(3, f.dpi).max(1).min((rect.right - rect.left).max(1));
            let x = rect.left + (rect.right - rect.left - w) / 2;
            let r = RECT {
                left: x,
                top: rect.top,
                right: x + w,
                bottom: rect.top + w,
            };
            pill(dc, &r, f.palette.pin_marker, w);
        }
        let muted = match t.kind {
            Item::Clock | Item::MenuTarget => true,
            #[cfg(feature = "status")]
            Item::Status => true,
            _ => false,
        };
        let color = if muted {
            f.palette.muted
        } else {
            f.palette.text
        };
        SetTextColor(dc, color);
        let control = match t.kind {
            Item::Files => Some(Glyph::Folder),
            Item::Launcher => Some(if t.label == "Back" {
                Glyph::Back
            } else {
                Glyph::Grid
            }),
            Item::Close => Some(Glyph::Exit),
            Item::Next => Some(Glyph::Next),
            _ => None,
        };
        if let Some(g) = control {
            glyph(dc, &rect, g, color, f.dpi, &pens);
            add_tip(&mut tips, f, t, collect_tips);
            continue;
        }
        #[cfg(feature = "status")]
        if let Some(status) = t.status {
            status_glyph(dc, rect, status, color, f.dpi, &pens);
            add_tip(&mut tips, f, t, collect_tips);
            continue;
        }
        if matches!(t.kind, Item::Clock)
            && matches!(f.clock_format, ClockFormat::YmdHm | ClockFormat::DmyHm)
        {
            if let Some((date, time)) = t
                .label
                .split_once(' ')
                .filter(|(date, time)| date.len() >= 8 && time.contains(':'))
            {
                let mid = rect.top + (rect.bottom - rect.top) / 2;
                let top = RECT {
                    bottom: mid,
                    ..rect
                };
                let lower = RECT { top: mid, ..rect };
                centered_text(dc, top, time);
                centered_text(dc, lower, date);
                continue;
            }
        }
        let is_task = matches!(t.kind, Item::Window(_) | Item::Pin(_));
        let icon_only = is_task && matches!(f.style, WindowStyle::Icons);
        if icon_only {
            let px = scale(27, f.dpi)
                .min(rect.right - rect.left - 2)
                .min(rect.bottom - rect.top - 4)
                .max(1);
            let drawn = t.icon.as_ref().is_some_and(|icon| {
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
                ) != 0
            });
            if !drawn {
                glyph(dc, &rect, Glyph::Window, color, f.dpi, &pens);
            }
            add_tip(&mut tips, f, t, collect_tips);
            continue;
        }
        let align = if is_task || matches!(t.kind, Item::MenuTarget) {
            rect.left += margin;
            rect.right -= margin;
            if is_task {
                let px = scale(22, f.dpi).min(rect.bottom - rect.top - 2).max(1);
                if rect.right - rect.left >= px + margin + 8 {
                    let icon_rect = RECT {
                        right: rect.left + px,
                        ..rect
                    };
                    let drawn = t.icon.as_ref().is_some_and(|icon| {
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
                        ) != 0
                    });
                    if !drawn {
                        glyph(dc, &icon_rect, Glyph::Window, color, f.dpi, &pens);
                    }
                    rect.left += px + margin / 2;
                }
            }
            DT_LEFT
        } else {
            DT_CENTER
        };
        let text = wide(&t.label);
        if collect_tips && is_task {
            let mut extent = zeroed();
            let measured =
                GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut extent) != 0;
            if matches!(t.kind, Item::Pin(_)) || !measured || extent.cx > rect.right - rect.left {
                add_tip(&mut tips, f, t, true);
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
    tips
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
        let radius = radius.max(0).min(w / 2).min(h / 2);
        if radius <= 0 {
            if SetWindowRgn(hwnd, null_mut(), 0) == 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(());
        }
        let bands = crate::composite::mask_bands(w, h, radius);
        if bands.is_empty() {
            return Err(fail("invalid rounded dock mask"));
        }
        // Use the very same nonzero-coverage predicate as the CPU compositor.
        let shape = CreateRectRgn(0, 0, 0, 0);
        if shape.is_null() {
            return Err(io::Error::last_os_error());
        }
        for b in bands {
            let part = CreateRectRgn(b.left, b.top, b.right, b.bottom);
            if part.is_null() {
                DeleteObject(shape as HGDIOBJ);
                return Err(io::Error::last_os_error());
            }
            let result = CombineRgn(shape, shape, part, RGN_OR);
            DeleteObject(part as HGDIOBJ);
            if result == 0 {
                DeleteObject(shape as HGDIOBJ);
                return Err(fail("could not combine dock mask"));
            }
        }
        // No intermediate redraw. USER32 owns final HRGN only on success.
        if SetWindowRgn(hwnd, shape, 0) == 0 {
            DeleteObject(shape as HGDIOBJ);
            return Err(io::Error::last_os_error());
        }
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
            draw_contents(dc, f, true, false)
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
    value: super::status::Reading,
    next: Instant,
}
#[cfg(feature = "status")]
impl StatusState {
    fn new() -> Self {
        Self {
            value: super::status::read_status(),
            next: Instant::now() + Duration::from_secs(15),
        }
    }
    fn refresh(&mut self) -> bool {
        if Instant::now() < self.next {
            return false;
        }
        self.next = Instant::now() + Duration::from_secs(15);
        let next = super::status::read_status();
        if next == self.value {
            false
        } else {
            self.value = next;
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
    shape: Option<(i32, i32, i32)>,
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
            shape: None,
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
    fn update(
        &mut self,
        h: HWND,
        c: &Context,
        edge: Edge,
        guard: Option<&Replacement>,
    ) -> io::Result<()> {
        self.normalize(c);
        if guard.is_some_and(|g| !g.healthy()) {
            return Err(fail("replacement work area ownership changed"));
        }
        let d = dpi(h);
        let bounds = area(guard)?;
        if guard.is_some() && bounds.3 - bounds.1 < reserve_height(self.layout, d, self.density) {
            return Err(fail("reserved work area is smaller than the dock"));
        }
        let gap = effective_gap(self.layout, d, self.density, guard.is_some());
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
            let moved = GetWindowRect(h, &mut current) == 0
                || IsWindowVisible(h) == 0
                || (current.left, current.top, current.right, current.bottom) != target;
            let shape = (
                target.2 - target.0,
                target.3 - target.1,
                dock::rounding(self.layout, d),
            );
            let shape_changed = self.shape != Some(shape);
            if moved || shape_changed {
                FRAME.set(None);
                clear_painted();
                notify_tip_refresh(h);
                // Match the new shaped region before showing or resizing it.
                if shape_changed {
                    apply_region(h, shape.0, shape.1, shape.2)?;
                    self.shape = Some(shape);
                }
                if moved
                    && SetWindowPos(
                        h,
                        HWND_TOPMOST,
                        target.0,
                        target.1,
                        shape.0,
                        shape.1,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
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
        let mut extractions = 1usize;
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
                Item::Files => (Target::Files, "Open files".into()),
                Item::Launcher => (
                    Target::LaunchMenu,
                    if self.launcher_open {
                        "Back"
                    } else {
                        "Quick launch"
                    }
                    .into(),
                ),
                Item::Pin(i) => {
                    let Some(pin) = self.pins.get(i) else {
                        continue;
                    };
                    if visible < VISIBLE_ICON_CAP {
                        icon =
                            self.icons
                                .pin(i, &pin.path, &mut extractions, &mut self.icons_pending);
                        visible += 1;
                    }
                    (Target::Pin(i), pin.label.clone())
                }
                Item::Window(i) => {
                    let Some(w) = c.state.windows.get(i) else {
                        continue;
                    };
                    let id = Identity::from(w);
                    if visible < VISIBLE_ICON_CAP {
                        icon = self.icons.get(
                            id,
                            &mut budget,
                            &mut extractions,
                            &mut self.icons_pending,
                        );
                        visible += 1;
                    }
                    active = w.id == foreground;
                    (
                        Target::Window(id),
                        labels.get_mut(i).map(std::mem::take).unwrap_or_default(),
                    )
                }
                Item::Next => (Target::More, "More windows / pins".into()),
                Item::Clock => (Target::None, c.state.clock.clone()),
                #[cfg(feature = "status")]
                Item::Status => (
                    Target::Status,
                    self.status
                        .as_ref()
                        .map(|v| v.value.tooltip())
                        .unwrap_or_default(),
                ),
                Item::Close => (Target::Exit, "Exit lite-shell".into()),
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
                #[cfg(feature = "status")]
                status: if matches!(kind, Item::Status) {
                    self.status.as_ref().map(|s| s.value)
                } else {
                    None
                },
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
            clock_format: self.clock_format,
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
fn area(guard: Option<&Replacement>) -> io::Result<(i32, i32, i32, i32)> {
    if let Some(g) = guard {
        Ok(g.reserved_bounds())
    } else {
        work_area()
    }
}
fn effective_gap(layout: DockLayout, dpi: u32, density: Density, reserved: bool) -> i32 {
    let margin = dock::margin(layout, dpi);
    if reserved {
        margin.min((512 - scaled(dpi, density)) / 2)
    } else {
        margin
    }
}
fn reserve_height(layout: DockLayout, dpi: u32, density: Density) -> i32 {
    (scaled(dpi, density) + 2 * effective_gap(layout, dpi, density, true)).clamp(1, 512)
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
        // the watchdog restores its exact work-area snapshot and native taskbar.
        let bottom = matches!(edge, Edge::Bottom);
        let mut current_dpi = dpi(h);
        let reserved_height = reserve_height(layout, current_dpi, density);
        // The watchdog owns SPI_SETWORKAREA and exact recovery of both
        // previous work area and tray visibility. No second reservation API.
        let guard = if replace {
            Some(Replacement::arm(hide_secondary, bottom, reserved_height)?)
        } else {
            None
        };
        let result = (|| -> io::Result<()> {
            if guard.as_ref().is_some_and(|g| !g.healthy()) {
                return Err(fail("replacement topology changed before reservation"));
            }
            if replace {
                ui.update(h, &c, edge, guard.as_ref())?;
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
                            ui.update(h, &c, edge, guard.as_ref())?;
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
                                ui.update(h, &c, edge, guard.as_ref())?;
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
                            ui.update(h, &c, edge, guard.as_ref())?;
                            continue;
                        }
                        REPOSITION | DISPLAY_CHANGE => {
                            if replace
                                && (msg.message == DISPLAY_CHANGE
                                    || guard.as_ref().is_some_and(|g| !g.healthy()))
                            {
                                return Err(fail(
                                    "display/work area changed: replacement stopped; restart",
                                ));
                            }
                            tips.hide();
                            let d = dpi(h);
                            if replace && reserve_height(layout, d, density) != reserved_height {
                                return Err(fail(
                                    "DPI changed reserved height: replacement restored; restart",
                                ));
                            }
                            if current_dpi != d {
                                current_dpi = d;
                                font.set(d, density);
                            }
                            ui.update(h, &c, edge, guard.as_ref())?;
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
                                        let bounds = area(guard.as_ref())?;
                                        let width = (bounds.2
                                            - bounds.0
                                            - 2 * effective_gap(
                                                layout,
                                                dpi(h),
                                                density,
                                                guard.is_some(),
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
                            ui.update(h, &c, edge, guard.as_ref())?;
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
