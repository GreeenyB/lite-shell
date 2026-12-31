//! Native color treatment only. No external rendering engine or undocumented
//! theme ordinals. GDI brushes live until the parent and all children close.
use super::{colorref_rgb as colorref, palette, FmTheme, Palette, Sort, SortKey};
use std::{cell::Cell, io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{
        Controls::*,
        Input::KeyboardAndMouse::GetFocus,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};
#[derive(Clone, Copy)]
struct Skin {
    p: Palette,
    bg: HBRUSH,
    surface: HBRUSH,
    raised: HBRUSH,
    pressed: HBRUSH,
    border: HBRUSH,
    accent: HBRUSH,
}
thread_local! {
    static ACTIVE:Cell<Option<Skin>>=const{Cell::new(None)};
    static HEADER_HWND:Cell<HWND>=const{Cell::new(null_mut())};
    static LIST_HWND:Cell<HWND>=const{Cell::new(null_mut())};
    static SORT:Cell<Sort>=const{Cell::new(Sort{key:SortKey::Name,descending:false})};
    static DEEP_SCOPE:Cell<bool>=const{Cell::new(false)};
    static SORT_ACTIVE:Cell<bool>=const{Cell::new(true)};
}
pub struct SkinGuard {
    brushes: [HBRUSH; 6],
}
impl SkinGuard {
    pub fn install(theme: FmTheme) -> io::Result<Self> {
        let p = palette(theme);
        let colors = [
            p.background,
            p.surface,
            p.raised,
            p.pressed,
            p.border,
            p.accent,
        ];
        let mut brushes = [null_mut(); 6];
        for (i, rgb) in colors.into_iter().enumerate() {
            brushes[i] = unsafe { CreateSolidBrush(colorref(rgb)) };
            if brushes[i].is_null() {
                for b in brushes {
                    if !b.is_null() {
                        unsafe {
                            DeleteObject(b);
                        }
                    }
                }
                return Err(io::Error::other("Cannot allocate FM palette brushes."));
            }
        }
        ACTIVE.with(|c| {
            c.set(Some(Skin {
                p,
                bg: brushes[0],
                surface: brushes[1],
                raised: brushes[2],
                pressed: brushes[3],
                border: brushes[4],
                accent: brushes[5],
            }))
        });
        Ok(Self { brushes })
    }
}
impl Drop for SkinGuard {
    fn drop(&mut self) {
        INPUT_FRAMES.with(|f| f.set([None; 3]));
        ACTIVE.with(|c| c.set(None));
        HEADER_HWND.with(|c| c.set(null_mut()));
        LIST_HWND.with(|c| c.set(null_mut()));
        for b in self.brushes {
            unsafe {
                DeleteObject(b);
            }
        }
    }
}
pub fn untheme(h: HWND) {
    // Documented empty application/theme strings disable visual styles for the
    // control, leaving standard GDI colors and owner-drawn button faces.
    let empty = [0u16];
    unsafe {
        SetWindowTheme(h, empty.as_ptr(), empty.as_ptr());
    }
}
pub fn attach_list(list: HWND) -> io::Result<HWND> {
    let header = unsafe { SendMessageW(list, LVM_GETHEADER, 0, 0) } as HWND;
    if header.is_null() {
        return Err(io::Error::other("Report ListView has no header."));
    }
    untheme(list);
    untheme(header);
    // Documented header hover tracking; preserve every other native style.
    unsafe {
        let style = GetWindowLongW(header, GWL_STYLE);
        SetWindowLongW(header, GWL_STYLE, style | HDS_HOTTRACK as i32);
    }
    if let Some(s) = ACTIVE.with(Cell::get) {
        unsafe {
            SendMessageW(list, LVM_SETBKCOLOR, 0, colorref(s.p.surface) as isize);
            SendMessageW(list, LVM_SETTEXTBKCOLOR, 0, colorref(s.p.surface) as isize);
            SendMessageW(list, LVM_SETTEXTCOLOR, 0, colorref(s.p.text) as isize);
        }
    }
    HEADER_HWND.with(|c| c.set(header));
    LIST_HWND.with(|c| c.set(list));
    if unsafe { SetWindowSubclass(list, Some(list_header_subclass), 1, header as usize) } == 0 {
        return Err(io::Error::other(
            "Cannot install same-thread native report-header styling.",
        ));
    }
    Ok(header)
}
pub fn set_sort(sort: Sort) {
    SORT.with(|c| c.set(sort));
    SORT_ACTIVE.with(|c| c.set(true));
    let header = HEADER_HWND.with(Cell::get);
    if !header.is_null() {
        unsafe {
            InvalidateRect(header, std::ptr::null(), 1);
        }
    }
}
pub fn set_deep_scope(enabled: bool) {
    DEEP_SCOPE.with(|d| d.set(enabled));
    SORT_ACTIVE.with(|c| c.set(!enabled));
    let h = HEADER_HWND.with(Cell::get);
    if !h.is_null() {
        unsafe {
            InvalidateRect(h, std::ptr::null(), 1);
        }
    }
}
fn header_text(index: usize, sort: Sort) -> &'static str {
    if !SORT_ACTIVE.with(Cell::get) {
        return match index {
            0 => "Relative path",
            1 => "Size",
            2 => "Modified UTC",
            _ => "",
        };
    }
    if index == 0 && DEEP_SCOPE.with(Cell::get) {
        return match (sort.key, sort.descending) {
            (SortKey::Name, false) => "Relative path ↑",
            (SortKey::Name, true) => "Relative path ↓",
            _ => "Relative path",
        };
    }
    match (index, sort.key, sort.descending) {
        (0, SortKey::Name, false) => "Name ↑",
        (0, SortKey::Name, true) => "Name ↓",
        (1, SortKey::Size, false) => "Size ↑",
        (1, SortKey::Size, true) => "Size ↓",
        (2, SortKey::Modified, false) => "Modified UTC ↑",
        (2, SortKey::Modified, true) => "Modified UTC ↓",
        (0, _, _) => "Name",
        (1, _, _) => "Size",
        (2, _, _) => "Modified UTC",
        _ => "",
    }
}
/// These owner-draw/custom-draw DCs belong to native controls. Restore
/// their colors, bk mode and other state before returning the callback.
struct SavedDc(HDC, i32);
impl SavedDc {
    fn capture(dc: HDC) -> Self {
        Self(dc, unsafe { SaveDC(dc) })
    }
}
impl Drop for SavedDc {
    fn drop(&mut self) {
        if self.1 != 0 {
            unsafe {
                RestoreDC(self.0, self.1);
            }
        }
    }
}

unsafe fn button(root: HWND, s: Skin, lp: LPARAM) -> Option<LRESULT> {
    if lp == 0 {
        return None;
    }
    // WM_DRAWITEM is a synchronous message from our native control. Read its
    // transient data locally; never store or post this pointer.
    let d = unsafe { &*(lp as *const DRAWITEMSTRUCT) };
    if d.CtlType != ODT_BUTTON || d.hwndItem.is_null() || unsafe { GetParent(d.hwndItem) } != root {
        return None;
    }
    let _dc = SavedDc::capture(d.hDC);
    let disabled = d.itemState & ODS_DISABLED != 0;
    let pressed = d.itemState & ODS_SELECTED != 0;
    let focused = d.itemState & ODS_FOCUS != 0;
    let fill = if pressed { s.pressed } else { s.raised };
    let outline = if focused && !disabled {
        s.accent
    } else {
        s.border
    };
    let mut r = d.rcItem;
    let mut text = [0u16; 128];
    unsafe {
        FillRect(d.hDC, &r, fill);
        FrameRect(d.hDC, &r, outline);
        SetBkMode(d.hDC, TRANSPARENT as i32);
        SetTextColor(d.hDC, colorref(if disabled { s.p.muted } else { s.p.text }));
        let n = GetWindowTextW(d.hwndItem, text.as_mut_ptr(), text.len() as i32);
        r.left = r.left.saturating_add(4);
        r.right = r.right.saturating_sub(4);
        DrawTextW(
            d.hDC,
            text.as_ptr(),
            n.max(0),
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }
    Some(1)
}

unsafe fn combo(root: HWND, s: Skin, lp: LPARAM) -> Option<LRESULT> {
    if lp == 0 {
        return None;
    }
    let d = unsafe { &*(lp as *const DRAWITEMSTRUCT) };
    if d.CtlType != ODT_COMBOBOX || d.hwndItem.is_null() || unsafe { GetParent(d.hwndItem) } != root
    {
        return None;
    }
    let _dc = SavedDc::capture(d.hDC);
    let selected = d.itemState & ODS_SELECTED != 0;
    let disabled = d.itemState & ODS_DISABLED != 0;
    let mut r = d.rcItem;
    unsafe {
        FillRect(d.hDC, &r, if selected { s.pressed } else { s.surface });
        if d.itemState & ODS_FOCUS != 0 {
            FrameRect(d.hDC, &r, s.accent);
        }
        SetBkMode(d.hDC, TRANSPARENT as i32);
        SetTextColor(d.hDC, colorref(if disabled { s.p.muted } else { s.p.text }));
        if d.itemID != u32::MAX {
            // This is our own bounded native string list. Query its UTF-16
            // length synchronously before allocating the temporary buffer.
            let n = SendMessageW(d.hwndItem, CB_GETLBTEXTLEN, d.itemID as usize, 0);
            if (0..=33_000).contains(&n) {
                let mut b = vec![0u16; n as usize + 1];
                let got = SendMessageW(
                    d.hwndItem,
                    CB_GETLBTEXT,
                    d.itemID as usize,
                    b.as_mut_ptr() as isize,
                );
                if got >= 0 && got <= n {
                    r.left = r.left.saturating_add(6);
                    r.right = r.right.saturating_sub(4);
                    DrawTextW(
                        d.hDC,
                        b.as_ptr(),
                        got as i32,
                        &mut r,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }
            }
        }
    }
    Some(1)
}
unsafe fn measure_combo(root: HWND, lp: LPARAM) -> Option<LRESULT> {
    if lp == 0 {
        return None;
    }
    let m = unsafe { &mut *(lp as *mut MEASUREITEMSTRUCT) };
    if m.CtlType != ODT_COMBOBOX {
        return None;
    }
    let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(root) }.clamp(96, 768);
    m.itemHeight = 22 * dpi / 96;
    Some(1)
}

// Row/subitem colors are completely reset from actual selection on every
// item draw. CDIS_FOCUS/CDIS_SELECTED in customdraw are NOT the authority.
unsafe fn list_row_draw(s: Skin, list: HWND, lp: LPARAM) -> Option<LRESULT> {
    if lp == 0 || list.is_null() {
        return None;
    }
    let hdr = unsafe { &*(lp as *const NMHDR) };
    if hdr.code != NM_CUSTOMDRAW || hdr.hwndFrom != list {
        return None;
    }
    let base = unsafe { &*(lp as *const NMCUSTOMDRAW) };
    let stage = base.dwDrawStage;
    if stage == CDDS_PREPAINT {
        return Some(CDRF_NOTIFYITEMDRAW as isize);
    }
    if stage == CDDS_ITEMPREPAINT || stage == (CDDS_ITEMPREPAINT | CDDS_SUBITEM) {
        let item = base.dwItemSpec;
        let count = unsafe { SendMessageW(list, LVM_GETITEMCOUNT, 0, 0) }.max(0) as usize;
        let selected = item < count
            && unsafe { SendMessageW(list, LVM_GETITEMSTATE, item, LVIS_SELECTED as isize) }
                & LVIS_SELECTED as isize
                != 0
            && unsafe { SendMessageW(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) }
                == item as isize;
        // Extended payload is used only at native ListView item/subitem stage.
        let cd = unsafe { &mut *(lp as *mut NMLVCUSTOMDRAW) };
        cd.clrText = colorref(if selected {
            s.p.selected_text
        } else {
            s.p.text
        });
        cd.clrTextBk = colorref(if selected { s.p.selection } else { s.p.surface });
        return Some(
            (CDRF_NEWFONT
                | if stage == CDDS_ITEMPREPAINT {
                    CDRF_NOTIFYSUBITEMDRAW
                } else {
                    0
                }) as isize,
        );
    }
    Some(CDRF_DODEFAULT as isize)
}
unsafe fn header_customdraw(s: Skin, header: HWND, lp: LPARAM) -> Option<LRESULT> {
    if lp == 0 || header.is_null() {
        return None;
    }
    let hdr = unsafe { &*(lp as *const NMHDR) };
    if hdr.code != NM_CUSTOMDRAW || hdr.hwndFrom != header {
        return None;
    }
    let cd = unsafe { &*(lp as *const NMCUSTOMDRAW) };
    if cd.dwDrawStage == CDDS_PREPAINT {
        let mut r: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetClientRect(header, &mut r) } != 0 {
            unsafe {
                FillRect(cd.hdc, &r, s.raised);
            }
        }
        return Some((CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT) as isize);
    }
    if cd.dwDrawStage == CDDS_ITEMPREPAINT {
        let _dc = SavedDc::capture(cd.hdc);
        let mut r = cd.rc;
        let label = header_text(cd.dwItemSpec, SORT.with(Cell::get));
        let mut b = [0u16; 64];
        let mut n = 0;
        for ch in label.encode_utf16().take(63) {
            b[n] = ch;
            n += 1;
        }
        unsafe {
            let hot = cd.uItemState & (CDIS_HOT | CDIS_SELECTED) != 0;
            FillRect(cd.hdc, &r, if hot { s.pressed } else { s.raised });
            let divider = RECT {
                left: r.right.saturating_sub(1),
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            };
            FillRect(cd.hdc, &divider, s.border);
            SetBkMode(cd.hdc, TRANSPARENT as i32);
            SetTextColor(cd.hdc, colorref(s.p.text));
            r.left = r.left.saturating_add(8);
            r.right = r.right.saturating_sub(5);
            DrawTextW(
                cd.hdc,
                b.as_ptr(),
                n as i32,
                &mut r,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }
        return Some(CDRF_SKIPDEFAULT as isize);
    }
    if cd.dwDrawStage == CDDS_POSTPAINT {
        // Native header may paint the space after the last column itself.
        // Refill only uncovered trailing band, never any real column/text.
        let mut client: RECT = unsafe { std::mem::zeroed() };
        let count = unsafe { SendMessageW(header, HDM_GETITEMCOUNT, 0, 0) }.clamp(0, 3) as usize;
        if unsafe { GetClientRect(header, &mut client) } != 0 && count > 0 {
            let mut last = None;
            for i in 0..count {
                let mut item: RECT = unsafe { std::mem::zeroed() };
                if unsafe { SendMessageW(header, HDM_GETITEMRECT, i, (&raw mut item) as isize) }
                    != 0
                {
                    last = Some(last.map_or(item.right, |x: i32| x.max(item.right)));
                } else {
                    return Some(CDRF_DODEFAULT as isize);
                }
            }
            if let Some(right) = last {
                client.left = right.clamp(client.left, client.right);
                if client.left < client.right {
                    unsafe {
                        FillRect(cd.hdc, &client, s.raised);
                    }
                }
            }
        }
    }
    Some(CDRF_DODEFAULT as isize)
}
// The report header's actual parent is the ListView, not the FM root.
// Subclass the native list only for its own header's synchronous draw message;
// never override click, keyboard, selection, resize or accessibility handling.
unsafe extern "system" fn list_header_subclass(
    hwnd: HWND,
    m: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if m == WM_NOTIFY {
        if let Some(s) = ACTIVE.with(Cell::get) {
            if let Some(result) = unsafe { header_customdraw(s, data as HWND, lp) } {
                return result;
            }
        }
    }
    if m == WM_NCDESTROY {
        unsafe {
            RemoveWindowSubclass(hwnd, Some(list_header_subclass), id);
        }
        HEADER_HWND.with(|c| c.set(null_mut()));
        LIST_HWND.with(|c| c.set(null_mut()));
    }
    unsafe { DefSubclassProc(hwnd, m, wp, lp) }
}
/// Two flat file/folder silhouettes and one blocked-entry variant. Use a
/// private 32-bit alpha image list; no shell icon handler, thumbnail or I/O.
pub struct SmallImages {
    handle: HIMAGELIST,
}
impl SmallImages {
    pub fn new(dpi: u32) -> io::Result<Self> {
        let sz = (16 * dpi.clamp(96, 768) / 96).clamp(16, 48) as i32;
        let handle = unsafe { ImageList_Create(sz, sz, ILC_COLOR32, 3, 0) };
        if handle == 0 {
            return Err(io::Error::other("Cannot allocate FM glyph list."));
        }
        let images = Self { handle };
        for kind in 0..3 {
            let bitmap = glyph_bitmap(sz, kind)?;
            let idx = unsafe { ImageList_Add(handle, bitmap, null_mut()) };
            unsafe {
                DeleteObject(bitmap);
            }
            if idx != kind {
                return Err(io::Error::other("Cannot add FM glyph."));
            }
        }
        Ok(images)
    }
    pub fn handle(&self) -> HIMAGELIST {
        self.handle
    }
}
impl Drop for SmallImages {
    fn drop(&mut self) {
        unsafe {
            ImageList_Destroy(self.handle);
        }
    }
}
fn glyph_bitmap(sz: i32, kind: i32) -> io::Result<HBITMAP> {
    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = sz;
    bmi.bmiHeader.biHeight = -sz;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let mut bits = std::ptr::null_mut();
    let bitmap =
        unsafe { CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
    if bitmap.is_null() || bits.is_null() {
        if !bitmap.is_null() {
            unsafe {
                DeleteObject(bitmap);
            }
        }
        return Err(io::Error::other("Cannot allocate local FM glyph bitmap."));
    }
    let px = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u32>(), (sz * sz) as usize) };
    // 32-bit ARGB DIB: zero background alpha, opaque drawn glyph pixels.
    px.fill(0);
    for y in 0..sz {
        for x in 0..sz {
            let a = x * 16 / sz;
            let b = y * 16 / sz;
            let rgb = if kind == 0 {
                // Folder tab, neutral-gold body, modest outline.
                if (2..8).contains(&a) && (3..6).contains(&b) {
                    Some(0xd2ac63)
                } else if (1..15).contains(&a) && (5..14).contains(&b) {
                    Some(if b == 5 || b == 13 || a == 1 || a == 14 {
                        0xa1804a
                    } else {
                        0xd5b373
                    })
                } else {
                    None
                }
            } else if (4..13).contains(&a)
                && (2..15).contains(&b)
                && !(a >= 10 && b < 5 && a - 9 > b - 2)
            {
                if kind == 2 && a >= 8 && b >= 10 && a + b >= 20 && a + b <= 23 {
                    Some(0xe18989)
                } else {
                    Some(
                        if a == 4 || a == 12 || b == 2 || b == 14 || a >= 10 && b < 5 {
                            0x919ba8
                        } else {
                            0xc3cad5
                        },
                    )
                }
            } else {
                None
            };
            if let Some(rgb) = rgb {
                px[(y * sz + x) as usize] = 0xff000000 | rgb;
            }
        }
    }
    Ok(bitmap)
}

#[derive(Clone, Copy)]
pub struct InputFrame {
    pub hwnd: HWND,
    pub rect: RECT,
}
thread_local! {static INPUT_FRAMES:Cell<[Option<InputFrame>;3]>=const{Cell::new([None;3])};}
pub fn set_input_frames(root: HWND, frames: [Option<InputFrame>; 3]) {
    INPUT_FRAMES.with(|f| f.set(frames));
    invalidate_frames(root);
}
pub fn invalidate_frames(root: HWND) {
    // Only the low-cost parent surface is invalidated; native children retain
    // their own text/caret paint, protected by WS_CLIPCHILDREN.
    unsafe {
        InvalidateRect(root, std::ptr::null(), 0);
    }
}
unsafe fn paint_input_frames(root: HWND, s: Skin) -> LRESULT {
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    let dc = unsafe { BeginPaint(root, &mut ps) };
    if !dc.is_null() {
        let mut client: RECT = unsafe { std::mem::zeroed() };
        let focus = unsafe { GetFocus() };
        unsafe {
            if GetClientRect(root, &mut client) != 0 {
                FillRect(dc, &client, s.bg);
            }
            for frame in INPUT_FRAMES.with(Cell::get).into_iter().flatten() {
                if IsWindowVisible(frame.hwnd) == 0 {
                    continue;
                }
                FillRect(dc, &frame.rect, s.surface);
                let focused =
                    focus == frame.hwnd || (!focus.is_null() && IsChild(frame.hwnd, focus) != 0);
                FrameRect(dc, &frame.rect, if focused { s.accent } else { s.border });
            }
        }
        unsafe {
            EndPaint(root, &ps);
        }
    }
    0
}
pub unsafe fn message(root: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let s = ACTIVE.with(Cell::get)?;
    match m {
        WM_PAINT => Some(unsafe { paint_input_frames(root, s) }),
        WM_ERASEBKGND => {
            let mut r: RECT = unsafe { std::mem::zeroed() };
            if unsafe { GetClientRect(root, &mut r) } != 0 {
                unsafe {
                    FillRect(wp as HDC, &r, s.bg);
                }
                Some(1)
            } else {
                None
            }
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
            let (brush, bg) = match m {
                WM_CTLCOLORSTATIC => (s.bg, s.p.background),
                WM_CTLCOLORBTN => (s.raised, s.p.raised),
                _ => (s.surface, s.p.surface),
            };
            unsafe {
                SetBkMode(wp as HDC, OPAQUE as i32);
                SetBkColor(wp as HDC, colorref(bg));
                SetTextColor(wp as HDC, colorref(s.p.text));
            }
            Some(brush as isize)
        }
        WM_DRAWITEM => unsafe { button(root, s, lp).or_else(|| combo(root, s, lp)) },
        WM_MEASUREITEM => unsafe { measure_combo(root, lp) },
        WM_NOTIFY => unsafe {
            list_row_draw(s, LIST_HWND.with(Cell::get), lp)
                .or_else(|| header_customdraw(s, HEADER_HWND.with(Cell::get), lp))
        },
        _ => None,
    }
}
