//! On-demand native modeless panels. No thread, timer, global hook, command
//! interpreter, or deferred pointer crosses the owner message queue.
#![deny(unsafe_op_in_unsafe_fn)]
pub(super) use crate::flyout_model::{FlyoutAction, LauncherItem};
use crate::{
    flyout_model::{self as model, BoxRect, Palette, FILTER_CAP, LABEL_CAP},
    system_flyout_backend as backend,
};
use shell_core::{Accent, Theme};
use std::{
    cell::Cell,
    io,
    mem::{size_of, zeroed},
    panic::{catch_unwind, AssertUnwindSafe},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetLocalTime},
    UI::{
        Controls::{
            DRAWITEMSTRUCT, EM_SETCUEBANNER, EM_SETLIMITTEXT, MEASUREITEMSTRUCT, ODS_DISABLED,
            ODS_FOCUS, ODS_SELECTED, ODT_BUTTON, ODT_LISTBOX,
        },
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            EnableWindow, GetFocus, GetKeyState, IsWindowEnabled, SetFocus, VK_DOWN, VK_ESCAPE,
            VK_RETURN, VK_SHIFT, VK_TAB,
        },
        WindowsAndMessaging::*,
    },
};
const CLASS: &str = "LiteShell.OnDemandPanel.v08";
pub(super) const FLYOUT_EVENT: u32 = WM_APP + 70;
const CLOSED: usize = 0;
const EDIT: usize = 101;
const LIST: usize = 102;
const LAUNCH: usize = 103;
const EXIT: usize = 104;
const LESS: usize = 105;
const MUTE: usize = 106;
const MORE: usize = 107;
const BT_LIST: usize = 108;
const HEIGHT_LAUNCHER: i32 = 370;
const HEIGHT_CONTROL: i32 = 430;
const WIDTH: i32 = 360;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn fail(s: &str) -> io::Error {
    io::Error::other(s)
}
fn box_rect(r: RECT) -> BoxRect {
    BoxRect {
        l: r.left,
        t: r.top,
        r: r.right,
        b: r.bottom,
    }
}
fn client(hwnd: HWND) -> RECT {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    unsafe { GetClientRect(hwnd, &mut r) };
    r
}
fn rgb(rgb: u32) -> u32 {
    model::colorref(rgb)
}

#[derive(Clone, Copy)]
struct Route {
    window: HWND,
    owner: HWND,
    generation: usize,
    palette: Palette,
    bg: HBRUSH,
    field: HBRUSH,
    selected: HBRUSH,
    border: HBRUSH,
    row_height: u32,
    list: HWND,
    revision: usize,
    ready: bool,
}
#[derive(Clone, Copy)]
struct PendingPick {
    generation: usize,
    revision: usize,
    row: usize,
}
thread_local! {
    static PICK:Cell<Option<PendingPick>>=const{Cell::new(None)};
    static ROUTE:Cell<Option<Route>>=const{Cell::new(None)};
    static NEXT:Cell<usize>=const{Cell::new(0)};
    static REGISTERED:Cell<bool>=const{Cell::new(false)};
}
fn own_route(hwnd: HWND) -> Option<Route> {
    ROUTE.with(Cell::get).filter(|r| r.window == hwnd)
}
fn destroy_panel(r: Route, notify: bool) {
    // DestroyWindow can synchronously deactivate this popup. Disarm the
    // activation callback first to avoid recursive destruction.
    ROUTE.with(|slot| {
        if let Some(mut current) = slot.get() {
            if current.generation == r.generation && current.window == r.window {
                current.ready = false;
                slot.set(Some(current));
            }
        }
    });
    unsafe {
        DestroyWindow(r.window);
        if notify {
            PostMessageW(r.owner, FLYOUT_EVENT, CLOSED, r.generation as LPARAM);
        }
    }
}
fn draw_label(hdc: HDC, rect: RECT, control: HWND, text: &[u16], fg: u32, center: bool) {
    if text.is_empty() {
        return;
    }
    let font = unsafe { SendMessageW(control, WM_GETFONT, 0, 0) } as HFONT;
    let previous = if font.is_null() {
        null_mut()
    } else {
        unsafe { SelectObject(hdc, font) }
    };
    let mut r = rect;
    unsafe {
        let old_mode = SetBkMode(hdc, TRANSPARENT as i32);
        let old_color = SetTextColor(hdc, rgb(fg));
        DrawTextW(
            hdc,
            text.as_ptr(),
            text.len() as i32,
            &mut r,
            DT_NOPREFIX
                | DT_SINGLELINE
                | DT_VCENTER
                | DT_END_ELLIPSIS
                | if center { DT_CENTER } else { DT_LEFT },
        );
        if !previous.is_null() && previous as isize != -1 {
            SelectObject(hdc, previous);
        }
        if old_mode != 0 {
            SetBkMode(hdc, old_mode);
        }
        if old_color != u32::MAX {
            SetTextColor(hdc, old_color);
        }
    }
}
/// WM_DRAWITEM/WM_MEASUREITEM structures are consumed synchronously only;
/// no pointer is stored or routed into an asynchronous message.
fn wndproc_impl(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let route = own_route(hwnd);
    if let Some(r) = route {
        match msg {
            WM_COMMAND if r.ready => {
                let id = w & 0xffff;
                if matches!(id, EDIT | LIST | LAUNCH | EXIT | LESS | MUTE | MORE) {
                    // Only own child-control notifications, not arbitrary menu IDs.
                    let child = l as HWND;
                    if !child.is_null()
                        && unsafe { GetParent(child) } == hwnd
                        && unsafe { GetDlgCtrlID(child) } == id as i32
                    {
                        let notification = (w >> 16) & 0xffff;
                        let pick = (id == LIST && notification == LBN_DBLCLK as usize)
                            || (id == LAUNCH && notification == BN_CLICKED as usize);
                        if pick {
                            // Capture the row/revision from the actual list at the
                            // click; a queued filter refresh can never reinterpret it.
                            let row = unsafe { SendMessageW(r.list, LB_GETCURSEL, 0, 0) };
                            if row >= 0 && !r.list.is_null() && PICK.with(Cell::get).is_none() {
                                PICK.with(|p| {
                                    p.set(Some(PendingPick {
                                        generation: r.generation,
                                        revision: r.revision,
                                        row: row as usize,
                                    }))
                                });
                                if unsafe {
                                    PostMessageW(r.owner, FLYOUT_EVENT, w, r.generation as LPARAM)
                                } == 0
                                {
                                    PICK.with(|p| p.set(None));
                                }
                            }
                        } else {
                            unsafe {
                                PostMessageW(r.owner, FLYOUT_EVENT, w, r.generation as LPARAM);
                            }
                        }
                    }
                    return 0;
                }
            }
            WM_CLOSE => {
                destroy_panel(r, true);
                return 0;
            }
            WM_ACTIVATE if r.ready && w & 0xffff == WA_INACTIVE as usize => {
                destroy_panel(r, true);
                return 0;
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE if r.ready => {
                destroy_panel(r, true);
                return 0;
            }
            WM_ERASEBKGND => {
                let rect = client(hwnd);
                unsafe {
                    FillRect(w as HDC, &rect, r.bg);
                    FrameRect(w as HDC, &rect, r.border);
                }
                return 1;
            }
            WM_PAINT => {
                let mut paint: PAINTSTRUCT = unsafe { zeroed() };
                let dc = unsafe { BeginPaint(hwnd, &mut paint) };
                if !dc.is_null() {
                    let rect = client(hwnd);
                    unsafe {
                        FillRect(dc, &rect, r.bg);
                        FrameRect(dc, &rect, r.border);
                        EndPaint(hwnd, &paint);
                    }
                }
                return 0;
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
                let field = msg != WM_CTLCOLORSTATIC;
                unsafe {
                    SetTextColor(w as HDC, rgb(r.palette.text));
                    SetBkColor(
                        w as HDC,
                        rgb(if field { r.palette.field } else { r.palette.bg }),
                    );
                    SetBkMode(w as HDC, OPAQUE as i32);
                }
                return if field {
                    r.field as LRESULT
                } else {
                    r.bg as LRESULT
                };
            }
            WM_MEASUREITEM if l != 0 => {
                let m = unsafe { &mut *(l as *mut MEASUREITEMSTRUCT) };
                if m.CtlType == ODT_LISTBOX && matches!(m.CtlID as usize, LIST | BT_LIST) {
                    m.itemHeight = r.row_height;
                    return 1;
                }
            }
            WM_DRAWITEM if l != 0 => {
                let d = unsafe { *(l as *const DRAWITEMSTRUCT) };
                if unsafe { GetParent(d.hwndItem) } != hwnd {
                    return 0;
                }
                let button = d.CtlType == ODT_BUTTON
                    && matches!(d.CtlID as usize, LAUNCH | EXIT | LESS | MUTE | MORE);
                let list = d.CtlType == ODT_LISTBOX && matches!(d.CtlID as usize, LIST | BT_LIST);
                if !button && !list {
                    return 0;
                }
                let selected = d.itemState & ODS_SELECTED != 0;
                let disabled = d.itemState & ODS_DISABLED != 0;
                let fill = if selected { r.selected } else { r.field };
                unsafe {
                    FillRect(d.hDC, &d.rcItem, fill);
                    if button {
                        FrameRect(d.hDC, &d.rcItem, r.border);
                    }
                }
                let mut text = [0u16; LABEL_CAP * 2 + 1];
                let count = if button {
                    (unsafe { GetWindowTextW(d.hwndItem, text.as_mut_ptr(), text.len() as i32) })
                        as isize
                } else if d.itemID != u32::MAX {
                    let n =
                        unsafe { SendMessageW(d.hwndItem, LB_GETTEXTLEN, d.itemID as usize, 0) };
                    if n < 0 || n as usize >= text.len() {
                        0
                    } else {
                        unsafe {
                            SendMessageW(
                                d.hwndItem,
                                LB_GETTEXT,
                                d.itemID as usize,
                                text.as_mut_ptr() as LPARAM,
                            )
                        }
                    }
                } else {
                    0
                };
                if count > 0 && (count as usize) < text.len() {
                    let mut area = d.rcItem;
                    area.left = area.left.saturating_add(7);
                    area.right = area.right.saturating_sub(6);
                    draw_label(
                        d.hDC,
                        area,
                        d.hwndItem,
                        &text[..count as usize],
                        if selected {
                            r.palette.selected_text
                        } else if disabled {
                            r.palette.muted
                        } else if d.itemState & ODS_FOCUS != 0 {
                            r.palette.accent
                        } else {
                            r.palette.text
                        },
                        button,
                    );
                }
                if d.itemState & ODS_FOCUS != 0 {
                    unsafe {
                        DrawFocusRect(d.hDC, &d.rcItem);
                    }
                }
                return 1;
            }
            WM_NCDESTROY => {
                ROUTE.with(|slot| {
                    if slot.get().is_some_and(|current| {
                        current.window == hwnd && current.generation == r.generation
                    }) {
                        slot.set(None);
                        PICK.with(|p| p.set(None));
                    }
                });
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| wndproc_impl(hwnd, msg, w, l)))
        .unwrap_or_else(|_| unsafe { DefWindowProcW(hwnd, msg, w, l) })
}
#[derive(Default)]
struct Skin {
    bg: HBRUSH,
    field: HBRUSH,
    selected: HBRUSH,
    border: HBRUSH,
    font: HFONT,
    heading: HFONT,
    mono: HFONT,
}
impl Drop for Skin {
    fn drop(&mut self) {
        unsafe {
            for brush in [self.bg, self.field, self.selected, self.border] {
                if !brush.is_null() {
                    DeleteObject(brush);
                }
            }
            for font in [self.font, self.heading, self.mono] {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
        }
    }
}
fn font(name: &str, px: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -px.max(10),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            wide(name).as_ptr(),
        )
    }
}
impl Skin {
    fn new(p: Palette, px: i32) -> io::Result<Self> {
        let s = Self {
            bg: unsafe { CreateSolidBrush(rgb(p.bg)) },
            field: unsafe { CreateSolidBrush(rgb(p.field)) },
            selected: unsafe { CreateSolidBrush(rgb(p.selected)) },
            border: unsafe { CreateSolidBrush(rgb(p.border)) },
            font: font("Segoe UI", px, 400),
            heading: font("Segoe UI", (px * 5 / 4).max(12), 600),
            mono: font("Consolas", px * 9 / 10, 400),
        };
        if [
            s.bg, s.field, s.selected, s.border, s.font, s.heading, s.mono,
        ]
        .into_iter()
        .any(|h| h.is_null())
        {
            return Err(fail("Cannot allocate panel graphics resources."));
        }
        Ok(s)
    }
}
struct Layout {
    w: i32,
    h: i32,
    base_h: i32,
}
impl Layout {
    fn xy(&self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
        let a = x * self.w / WIDTH;
        let b = y * self.h / self.base_h;
        (
            a,
            b,
            ((x + w) * self.w / WIDTH - a).max(1),
            ((y + h) * self.h / self.base_h - b).max(1),
        )
    }
}
enum Content {
    Empty,
    Launcher {
        filter: HWND,
        list: HWND,
        info: HWND,
        launch: HWND,
        items: Vec<LauncherItem>,
        visible: Vec<usize>,
        applied_query: String,
    },
    Control {
        audio_label: HWND,
        buttons: [HWND; 3],
    },
}
pub(super) struct Flyout {
    hwnd: HWND,
    owner: HWND,
    generation: usize,
    skin: Option<Skin>,
    layout: Layout,
    content: Content,
    action: Option<FlyoutAction>,
}
impl Drop for Flyout {
    fn drop(&mut self) {
        self.close();
        if self.is_open() {
            // Exception-only fail-safe: avoid freeing a font/brush still used by a live HWND.
            std::mem::forget(self.skin.take());
        }
    }
}
impl Flyout {
    fn create(
        owner: HWND,
        anchor: RECT,
        theme: Theme,
        accent: Accent,
        title: &str,
        base_h: i32,
    ) -> io::Result<Self> {
        if ROUTE.with(Cell::get).is_some() {
            return Err(fail("Close the existing panel first."));
        }
        if unsafe { IsWindow(owner) } == 0 {
            return Err(fail("The bar is no longer available."));
        }
        let dpi = unsafe { GetDpiForWindow(owner) }.clamp(96, 384) as i32;
        let monitor = unsafe { MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST) };
        let mut info: MONITORINFO = unsafe { zeroed() };
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return Err(fail("Cannot locate the panel monitor."));
        }
        let r = model::popup_rect(
            box_rect(info.rcWork),
            box_rect(anchor),
            WIDTH * dpi / 96,
            base_h * dpi / 96,
            5 * dpi / 96,
        )
        .ok_or_else(|| fail("Insufficient monitor space."))?;
        if r.width() < 225 * dpi / 96
            || r.height() < (if base_h == HEIGHT_CONTROL { 340 } else { 270 }) * dpi / 96
        {
            return Err(fail(
                "The current work area is too small to open the panel.",
            ));
        }
        let instance = unsafe { GetModuleHandleW(null()) };
        if instance.is_null() {
            return Err(io::Error::last_os_error());
        }
        let class = wide(CLASS);
        if !REGISTERED.with(Cell::get) {
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: null_mut(),
                hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class.as_ptr(),
            };
            if unsafe { RegisterClassW(&wc) } == 0 {
                return Err(io::Error::last_os_error());
            }
            REGISTERED.with(|slot| slot.set(true));
        }
        let palette = model::palette(theme, accent);
        let px = (14 * r.width() / WIDTH)
            .min(14 * r.height() / base_h)
            .max(11);
        let skin = Skin::new(palette, px)?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_CONTROLPARENT,
                class.as_ptr(),
                wide(title).as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                r.l,
                r.t,
                r.width(),
                r.height(),
                owner,
                null_mut(),
                instance,
                null(),
            )
        };
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        let generation = NEXT.with(|n| {
            let g = n.get().wrapping_add(1).max(1);
            n.set(g);
            g
        });
        ROUTE.with(|s| {
            s.set(Some(Route {
                window: hwnd,
                owner,
                generation,
                palette,
                bg: skin.bg,
                field: skin.field,
                selected: skin.selected,
                border: skin.border,
                row_height: (24 * r.height() / base_h).max(16) as u32,
                list: null_mut(),
                revision: 0,
                ready: false,
            }))
        });
        Ok(Self {
            hwnd,
            owner,
            generation,
            skin: Some(skin),
            layout: Layout {
                w: r.width(),
                h: r.height(),
                base_h,
            },
            content: Content::Empty,
            action: None,
        })
    }
    fn add(
        &self,
        class: &str,
        label: &str,
        id: usize,
        style: u32,
        rect: (i32, i32, i32, i32),
        font_kind: u8,
    ) -> io::Result<HWND> {
        let (x, y, w, h) = self.layout.xy(rect.0, rect.1, rect.2, rect.3);
        let h = unsafe {
            CreateWindowExW(
                0,
                wide(class).as_ptr(),
                wide(label).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                w,
                h,
                self.hwnd,
                id as HMENU,
                GetModuleHandleW(null()),
                null(),
            )
        };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let skin = self
            .skin
            .as_ref()
            .ok_or_else(|| fail("Panel skin unavailable."))?;
        let font = match font_kind {
            1 => skin.heading,
            2 => skin.mono,
            _ => skin.font,
        };
        unsafe {
            SendMessageW(h, WM_SETFONT, font as WPARAM, 1);
        };
        Ok(h)
    }
    fn label(&self, label: &str, rect: (i32, i32, i32, i32), font_kind: u8) -> io::Result<HWND> {
        self.add(
            "STATIC", label, 0, 0x0080, /* SS_LEFT | SS_NOPREFIX */
            rect, font_kind,
        )
    }
    fn button(&self, label: &str, id: usize, rect: (i32, i32, i32, i32)) -> io::Result<HWND> {
        self.add(
            "BUTTON",
            label,
            id,
            WS_TABSTOP | BS_OWNERDRAW as u32,
            rect,
            0,
        )
    }
    fn title(&self, title: &str) -> io::Result<HWND> {
        self.label(title, (16, 10, 270, 30), 1)?;
        self.button("Close", EXIT, (294, 11, 50, 28))
    }
    fn list(&self, id: usize, rect: (i32, i32, i32, i32)) -> io::Result<HWND> {
        self.add(
            "LISTBOX",
            "",
            id,
            WS_TABSTOP
                | WS_VSCROLL
                | (LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT | LBS_NOTIFY) as u32,
            rect,
            0,
        )
    }
    fn show(&self, focus: HWND) -> io::Result<()> {
        ROUTE.with(|s| {
            if let Some(mut r) = s.get() {
                if r.window == self.hwnd && r.generation == self.generation {
                    r.ready = true;
                    s.set(Some(r));
                }
            }
        });
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNORMAL);
            SetForegroundWindow(self.hwnd);
            SetFocus(focus);
        }
        if !self.is_open()
            || unsafe { GetForegroundWindow() } != self.hwnd
            || unsafe { GetFocus() } != focus
        {
            return Err(fail(
                "Could not activate the panel. Click the bar again to retry.",
            ));
        }
        Ok(())
    }
    pub(super) fn launcher(
        owner: HWND,
        anchor: RECT,
        theme: Theme,
        accent: Accent,
        items: Vec<LauncherItem>,
    ) -> io::Result<Self> {
        let mut f = Self::create(
            owner,
            anchor,
            theme,
            accent,
            "Quick Launch",
            HEIGHT_LAUNCHER,
        )?;
        f.title("Quick Launch")?;
        let filter = f.add(
            "EDIT",
            "",
            EDIT,
            WS_TABSTOP | (ES_AUTOHSCROLL | ES_LEFT) as u32,
            (16, 49, 328, 30),
            0,
        )?;
        unsafe {
            SendMessageW(filter, EM_SETLIMITTEXT, FILTER_CAP, 0);
            SendMessageW(
                filter,
                EM_SETCUEBANNER,
                0,
                wide("Filter windows and pins...").as_ptr() as LPARAM,
            );
        }
        f.label("Enter to open or focus; Esc to close", (16, 84, 328, 21), 0)?;
        let list = f.list(LIST, (16, 108, 328, 220))?;
        ROUTE.with(|slot| {
            if let Some(mut r) = slot.get() {
                r.list = list;
                slot.set(Some(r));
            }
        });
        let info = f.label("", (16, 334, 205, 25), 0)?;
        let launch = f.button("Open / focus", LAUNCH, (222, 332, 122, 29))?;
        f.content = Content::Launcher {
            filter,
            list,
            info,
            launch,
            items: model::bounded_items(items),
            visible: Vec::new(),
            applied_query: String::new(),
        };
        f.refilter();
        f.show(filter)?;
        Ok(f)
    }
    pub(super) fn control(
        owner: HWND,
        anchor: RECT,
        theme: Theme,
        accent: Accent,
        mut status_lines: Vec<String>,
        bluetooth: bool,
    ) -> io::Result<Self> {
        // These are one-shot, local read-only snapshots requested by opening
        // the panel. No background poll and no audio setting is performed.
        #[cfg(feature = "status")]
        if status_lines.is_empty() {
            let status = crate::status::read_status();
            status_lines.push(format!("System battery: {}", status.battery_label()));
            status_lines.push(format!("Physical system {}", status.ram_label()));
        }
        if status_lines.is_empty() {
            status_lines.push("System battery / RAM unavailable".into());
        }
        let status = status_lines
            .into_iter()
            .take(3)
            .map(|v| model::clean_label(&v, 65))
            .collect::<Vec<_>>()
            .join("\r\n");
        let mut battery_rows: Vec<String> = Vec::new();
        #[cfg(feature = "bluetooth")]
        if bluetooth {
            match backend::connected_bluetooth_batteries() {
                Ok(devices) => {
                    for d in devices.into_iter().take(32) {
                        battery_rows.push(format!(
                            "{}  {}",
                            model::clean_label(&d.name, 88),
                            d.percent
                                .filter(|n| *n <= 100)
                                .map_or_else(|| "--".into(), |n| format!("{n}%"))
                        ));
                    }
                }
                Err(_) => battery_rows.push("Battery information unavailable".into()),
            }
        }
        if battery_rows.is_empty() {
            battery_rows.push(
                if bluetooth {
                    "Connected device batteries unavailable"
                } else {
                    "Bluetooth battery check disabled"
                }
                .into(),
            );
        }
        let volume = backend::read_volume();
        let mut f = Self::create(
            owner,
            anchor,
            theme,
            accent,
            "Quick Control",
            HEIGHT_CONTROL,
        )?;
        let close = f.title("Quick Control")?;
        f.label(&status, (16, 47, 328, 50), 0)?;
        f.label("Bluetooth batteries (snapshot)", (16, 102, 328, 20), 0)?;
        let bt = f.list(BT_LIST, (16, 125, 328, 72))?;
        for item in battery_rows {
            let value = wide(&item);
            if unsafe { SendMessageW(bt, LB_ADDSTRING, 0, value.as_ptr() as LPARAM) } < 0 {
                break;
            }
        }
        let audio_label = f.label("", (16, 204, 328, 23), 0)?;
        let buttons = [
            f.button("Volume -", LESS, (16, 231, 99, 30))?,
            f.button("Mute / unmute", MUTE, (121, 231, 118, 30))?,
            f.button("Volume +", MORE, (245, 231, 99, 30))?,
        ];
        let (date, calendar) = calendar_text();
        f.label(&date, (16, 272, 328, 25), 1)?;
        f.label(&calendar, (16, 299, 328, 126), 2)?;
        f.content = Content::Control {
            audio_label,
            buttons,
        };
        f.volume_status(volume, None);
        f.show(close)?;
        Ok(f)
    }
    fn refilter(&mut self) {
        let Content::Launcher {
            filter,
            list,
            info,
            launch,
            items,
            visible,
            applied_query,
        } = &mut self.content
        else {
            return;
        };
        let mut query = [0u16; FILTER_CAP + 1];
        let n = unsafe { GetWindowTextW(*filter, query.as_mut_ptr(), query.len() as i32) }.max(0)
            as usize;
        let query = String::from_utf16_lossy(&query[..n.min(FILTER_CAP)]);
        *applied_query = query.clone();
        ROUTE.with(|slot| {
            if let Some(mut r) = slot.get() {
                if r.window == self.hwnd && r.generation == self.generation {
                    r.revision = r.revision.wrapping_add(1);
                    slot.set(Some(r));
                }
            }
        });
        unsafe {
            SendMessageW(*list, LB_RESETCONTENT, 0, 0);
        };
        visible.clear();
        if unsafe { SendMessageW(*list, LB_GETCOUNT, 0, 0) } != 0 {
            unsafe {
                EnableWindow(*launch, 0);
                SetWindowTextW(*info, wide("List could not be refreshed").as_ptr());
            };
            return;
        }
        for i in model::filtered(items, &query) {
            let label = wide(&items[i].label);
            let index = unsafe { SendMessageW(*list, LB_ADDSTRING, 0, label.as_ptr() as LPARAM) };
            if index != visible.len() as isize {
                unsafe {
                    SendMessageW(*list, LB_RESETCONTENT, 0, 0);
                };
                visible.clear();
                break;
            }
            visible.push(i);
        }
        unsafe {
            if !visible.is_empty() {
                SendMessageW(*list, LB_SETCURSEL, 0, 0);
            }
            EnableWindow(*launch, (!visible.is_empty()) as i32);
            SetWindowTextW(
                *info,
                wide(&format!("{} / {} entries", visible.len(), items.len())).as_ptr(),
            );
        }
    }
    fn choose(&mut self, pending: Option<PendingPick>) {
        if let Content::Launcher {
            filter,
            list,
            items,
            visible,
            applied_query,
            ..
        } = &self.content
        {
            let mut raw = [0u16; FILTER_CAP + 1];
            let n = unsafe { GetWindowTextW(*filter, raw.as_mut_ptr(), raw.len() as i32) }.max(0)
                as usize;
            if String::from_utf16_lossy(&raw[..n.min(FILTER_CAP)]) != *applied_query {
                self.refilter();
                return;
            }
            if unsafe { SendMessageW(*list, LB_GETCOUNT, 0, 0) } != visible.len() as isize {
                return;
            }
            let index = if let Some(pick) = pending {
                if !own_route(self.hwnd)
                    .is_some_and(|r| r.generation == pick.generation && r.revision == pick.revision)
                {
                    return;
                }
                Some(pick.row)
            } else {
                usize::try_from(unsafe { SendMessageW(*list, LB_GETCURSEL, 0, 0) }).ok()
            };
            if let Some(item) = index
                .and_then(|i| visible.get(i))
                .and_then(|i| items.get(*i))
            {
                self.action = Some(item.action);
                self.close();
            }
        }
    }
    fn volume_status(&mut self, volume: io::Result<backend::Volume>, note: Option<&str>) {
        let Content::Control {
            audio_label,
            buttons,
        } = &self.content
        else {
            return;
        };
        let valid = volume
            .as_ref()
            .is_ok_and(|v| v.scalar.is_finite() && (0.0..=1.0).contains(&v.scalar));
        let label = match volume {
            Ok(v) if valid => format!(
                "Audio {}%{}",
                (v.scalar * 100.0).round() as u8,
                if v.muted { " (muted)" } else { "" }
            ),
            _ => "Audio unavailable".into(),
        };
        let text = match note {
            Some(s) => format!("{} — {}", label, s),
            None => label,
        };
        unsafe {
            SetWindowTextW(*audio_label, wide(&text).as_ptr());
            for button in buttons {
                EnableWindow(*button, valid as i32);
            }
        }
    }
    fn change_volume(&mut self, id: usize) {
        let Content::Control { buttons, .. } = &self.content else {
            return;
        };
        let Some(button) = [LESS, MUTE, MORE]
            .iter()
            .position(|&v| v == id)
            .and_then(|n| buttons.get(n))
        else {
            return;
        };
        if unsafe { IsWindowEnabled(*button) } == 0 {
            return;
        }
        // One acquisition per user gesture: read, adjust and read back the
        // same endpoint. A simultaneous default device change cannot apply
        // an old endpoint's scalar to the new device.
        let action = match id {
            LESS => backend::VolumeAction::Down,
            MORE => backend::VolumeAction::Up,
            MUTE => backend::VolumeAction::ToggleMute,
            _ => return,
        };
        let changed = backend::change_volume(action);
        // An endpoint call may pump native messages. Do not update controls
        // if a focus loss closed this exact panel while the call was running.
        if self.is_open() {
            let note = changed.is_err().then_some("change unavailable");
            self.volume_status(changed, note);
        }
    }

    pub(super) fn hwnd(&self) -> HWND {
        self.hwnd
    }
    pub(super) fn is_open(&self) -> bool {
        !self.hwnd().is_null()
            && own_route(self.hwnd()).is_some_and(|r| r.generation == self.generation)
            && unsafe { IsWindow(self.hwnd()) } != 0
    }
    pub(super) fn close(&mut self) {
        if self.is_open() {
            if let Some(r) = own_route(self.hwnd) {
                destroy_panel(r, false);
            }
        }
        if !self.is_open() {
            self.hwnd = null_mut();
        }
    }
    pub(super) fn take_action(&mut self) -> Option<FlyoutAction> {
        self.action.take()
    }
    pub(super) fn handle_message(&mut self, m: &MSG) -> bool {
        if m.hwnd == self.owner && m.message == FLYOUT_EVENT {
            if m.lParam != self.generation as LPARAM || !self.is_open() {
                return true;
            }
            let id = m.wParam & 0xffff;
            let notification = (m.wParam >> 16) & 0xffff;
            match id {
                CLOSED | EXIT => self.close(),
                EDIT if notification == EN_CHANGE as usize => self.refilter(),
                LIST if notification == LBN_DBLCLK as usize => {
                    if let Some(pick) = PICK.with(|p| p.take()) {
                        self.choose(Some(pick));
                    }
                }
                LAUNCH if notification == BN_CLICKED as usize => {
                    if let Some(pick) = PICK.with(|p| p.take()) {
                        self.choose(Some(pick));
                    }
                }
                LESS | MUTE | MORE if notification == BN_CLICKED as usize => self.change_volume(id),
                _ => {}
            }
            return true;
        }
        if !self.is_open() || !(m.hwnd == self.hwnd || unsafe { IsChild(self.hwnd, m.hwnd) } != 0) {
            return false;
        }
        if m.message == WM_KEYDOWN {
            let vk = m.wParam as u16;
            if vk == VK_ESCAPE {
                self.close();
                return true;
            }
            if vk == VK_TAB {
                let shift = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
                let next = unsafe { GetNextDlgTabItem(self.hwnd, GetFocus(), shift as i32) };
                if !next.is_null() {
                    unsafe {
                        SetFocus(next);
                    }
                }
                return true;
            }
            if let Content::Launcher {
                filter,
                list,
                launch,
                ..
            } = &self.content
            {
                if vk == VK_RETURN && [*filter, *list, *launch].contains(&m.hwnd) {
                    if (m.lParam as usize) & (1 << 30) == 0 {
                        self.choose(None);
                    }
                    return true;
                }
                if vk == VK_DOWN && m.hwnd == *filter {
                    unsafe {
                        SetFocus(*list);
                    };
                    return true;
                }
            }
            // Native push/owner-draw buttons are keyboard-operable with Space;
            // Enter is also supported via the owned command path.
            if vk == VK_RETURN && (m.lParam as usize) & (1 << 30) == 0 {
                let id = unsafe { GetDlgCtrlID(m.hwnd) } as usize;
                if id == EXIT {
                    self.close();
                    return true;
                }
                if matches!(id, LESS | MORE | MUTE) && unsafe { IsWindowEnabled(m.hwnd) } != 0 {
                    self.change_volume(id);
                    return true;
                }
            }
        }
        false
    }
}
fn calendar_text() -> (String, String) {
    let mut time = unsafe { zeroed() };
    unsafe {
        GetLocalTime(&mut time);
    }
    let year = i32::from(time.wYear);
    let month = time.wMonth as u8;
    let Some(m) = backend::calendar_month(year, month) else {
        return ("Calendar unavailable".into(), String::new());
    };
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let date = format!(
        "{} {}   ·   Today {:02}",
        months[usize::from(month - 1)],
        m.year,
        time.wDay
    );
    let mut out = String::from(" Mo  Tu  We  Th  Fr  Sa  Su\r\n");
    for week in m.days.chunks(7) {
        for &day in week {
            if day == 0 {
                out.push_str("    ");
            } else if u16::from(day) == time.wDay {
                out.push_str(&format!("[{day:02}]"));
            } else {
                out.push_str(&format!(" {day:02} "));
            }
        }
        out.push_str("\r\n");
    }
    (date, out)
}
