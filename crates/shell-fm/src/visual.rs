//! Native color treatment only. No external rendering engine or undocumented
//! theme ordinals. GDI brushes live until the parent and all children close.
use super::{palette, FmTheme, Palette, Sort, SortKey};
use std::{cell::Cell, io, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{Controls::*, WindowsAndMessaging::*},
};
pub const fn colorref(rgb: u32) -> u32 {
    ((rgb & 0xff0000) >> 16) | (rgb & 0x00ff00) | ((rgb & 0xff) << 16)
}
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
    static LIST_HWND:Cell<HWND>=const{Cell::new(null_mut())};
    static HEADER_HWND:Cell<HWND>=const{Cell::new(null_mut())};
    static SORT:Cell<Sort>=const{Cell::new(Sort{key:SortKey::Name,descending:false})};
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
        ACTIVE.with(|c| c.set(None));
        LIST_HWND.with(|c| c.set(null_mut()));
        HEADER_HWND.with(|c| c.set(null_mut()));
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
    if let Some(s) = ACTIVE.with(Cell::get) {
        unsafe {
            SendMessageW(list, LVM_SETBKCOLOR, 0, colorref(s.p.surface) as isize);
            SendMessageW(list, LVM_SETTEXTBKCOLOR, 0, colorref(s.p.surface) as isize);
            SendMessageW(list, LVM_SETTEXTCOLOR, 0, colorref(s.p.text) as isize);
        }
    }
    LIST_HWND.with(|c| c.set(list));
    HEADER_HWND.with(|c| c.set(header));
    Ok(header)
}
pub fn set_sort(sort: Sort) {
    SORT.with(|c| c.set(sort));
    let header = HEADER_HWND.with(Cell::get);
    if !header.is_null() {
        unsafe {
            InvalidateRect(header, std::ptr::null(), 1);
        }
    }
}
fn header_text(index: usize, sort: Sort) -> &'static str {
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
unsafe fn customdraw(s: Skin, lp: LPARAM) -> Option<LRESULT> {
    if lp == 0 {
        return None;
    }
    let hdr = unsafe { &*(lp as *const NMHDR) };
    if hdr.code != NM_CUSTOMDRAW {
        return None;
    }
    let list = LIST_HWND.with(Cell::get);
    let header = HEADER_HWND.with(Cell::get);
    if hdr.hwndFrom == list && !list.is_null() {
        let cd = unsafe { &mut *(lp as *mut NMLVCUSTOMDRAW) };
        let stage = cd.nmcd.dwDrawStage;
        if stage == CDDS_PREPAINT {
            return Some(CDRF_NOTIFYITEMDRAW as isize);
        }
        if stage == CDDS_ITEMPREPAINT || stage == (CDDS_ITEMPREPAINT | CDDS_SUBITEM) {
            let selected = cd.nmcd.uItemState & CDIS_SELECTED != 0;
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
        return Some(CDRF_DODEFAULT as isize);
    }
    if hdr.hwndFrom == header && !header.is_null() {
        let cd = unsafe { &*(lp as *const NMCUSTOMDRAW) };
        if cd.dwDrawStage == CDDS_PREPAINT {
            return Some(CDRF_NOTIFYITEMDRAW as isize);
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
                FillRect(cd.hdc, &r, s.raised);
                FrameRect(cd.hdc, &r, s.border);
                SetBkMode(cd.hdc, TRANSPARENT as i32);
                SetTextColor(cd.hdc, colorref(s.p.text));
                r.left = r.left.saturating_add(8);
                r.right = r.right.saturating_sub(4);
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
        return Some(CDRF_DODEFAULT as isize);
    }
    None
}
pub unsafe fn message(root: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let s = ACTIVE.with(Cell::get)?;
    match m {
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
        WM_NOTIFY => unsafe { customdraw(s, lp) },
        _ => None,
    }
}
