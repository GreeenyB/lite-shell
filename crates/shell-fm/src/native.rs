//! The main window owns all its child controls. WndProc posts only scalar
//! notifications; Rust state stays on the message-loop stack, not in HWND.
use super::model::*;
use std::{
    env,
    ffi::OsStr,
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT},
    System::{
        Com::*, DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*,
        Threading::CreateMutexW,
    },
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
};
const CLASS: &str = "LiteShell.Files.v01";
const LAYOUT: u32 = WM_APP + 17;
const CMD: u32 = WM_APP + 18;
const UP: usize = 101;
const OPEN: usize = 102;
const COPY: usize = 103;
const SEARCH: usize = 104;
const LIST: usize = 105;
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
fn w(s: &str) -> Vec<u16> {
    wide(s.as_ref())
}
fn err(s: &str) -> io::Error {
    io::Error::other(s.to_owned())
}
pub fn show_error(s: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            w(s).as_ptr(),
            w("Lite Files").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
fn guard_local(path: &Path) -> io::Result<fs::Metadata> {
    let mut parts = path.components();
    let drive = match parts.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(letter) if letter.is_ascii_alphabetic() => letter,
            _ => return Err(err("Only local drive-letter paths are accepted.")),
        },
        _ => {
            return Err(err(
                "Use an absolute local drive-letter path, e.g. C:\\Users.",
            ))
        }
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(err("A drive-relative path is not supported."));
    }
    let mut here = PathBuf::from(format!("{}:\\", char::from(drive)));
    // Reject network and unknown drive types before any filesystem operation.
    if !matches!(
        unsafe { GetDriveTypeW(wide(here.as_os_str()).as_ptr()) },
        2 | 3 | 6
    ) {
        return Err(err("Network, optical and unknown drives are not browsed."));
    }
    let mut md = fs::symlink_metadata(&here)?;
    if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(err("Reparse points are not followed."));
    }
    for part in parts {
        match part {
            Component::Normal(n) if ordinary(n) => here.push(n),
            _ => return Err(err("Unsupported or reserved path component.")),
        }
        md = fs::symlink_metadata(&here)?;
        if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(err("Reparse points are not followed."));
        }
    }
    Ok(md)
}
fn list_dir(path: &Path) -> io::Result<(Vec<Entry>, bool, usize)> {
    if !guard_local(path)?.is_dir() {
        return Err(err("Not a directory."));
    }
    let mut result = Vec::new();
    let mut skipped = 0;
    let mut capped = false;
    for (n, item) in fs::read_dir(path)?.enumerate() {
        if n >= LIMIT {
            capped = true;
            break;
        }
        let Ok(e) = item else {
            skipped += 1;
            continue;
        };
        let name = e.file_name();
        let kind = if !ordinary(&name) {
            Kind::Blocked
        } else {
            match e.metadata() {
                Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => Kind::Blocked,
                Ok(m) if m.is_dir() => Kind::Dir,
                Ok(m) if m.is_file() => Kind::File,
                _ => Kind::Blocked,
            }
        };
        result.push(Entry { name, kind });
    }
    result.sort_unstable_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(&b.name)));
    Ok((result, capped, skipped))
}
fn copy_path(owner: HWND, p: &Path) -> io::Result<()> {
    let src = wide(p.as_os_str());
    // A moveable allocation belongs to the clipboard ONLY once SetClipboardData succeeds.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, src.len() * 2);
        if mem.is_null() {
            return Err(io::Error::last_os_error());
        }
        let dst = GlobalLock(mem).cast::<u16>();
        if dst.is_null() {
            let e = io::Error::last_os_error();
            GlobalFree(mem);
            return Err(e);
        }
        std::ptr::copy_nonoverlapping(src.as_ptr(), dst, src.len());
        GlobalUnlock(mem);
        if OpenClipboard(owner) == 0 {
            let e = io::Error::last_os_error();
            GlobalFree(mem);
            return Err(e);
        }
        let ok = EmptyClipboard() != 0 && !SetClipboardData(13, mem).is_null();
        let failure = if ok {
            None
        } else {
            Some(io::Error::last_os_error())
        };
        CloseClipboard();
        if let Some(e) = failure {
            GlobalFree(mem);
            return Err(e);
        }
    }
    Ok(())
}
unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // No heap state or fallible Rust code inside this OS callback.
    unsafe {
        match m {
            WM_SIZE => {
                PostMessageW(h, LAYOUT, 0, 0);
                0
            }
            WM_COMMAND => {
                PostMessageW(h, CMD, wp, lp);
                0
            }
            WM_DPICHANGED => {
                // Re-layout owned controls using GetDpiForWindow. Do not spin up a
                // renderer or dereference transient window-message pointers.
                PostMessageW(h, LAYOUT, 0, 0);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}
struct Mutex(HANDLE);
impl Drop for Mutex {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(self.0) != 0 {
                DestroyWindow(self.0);
            }
        }
    }
}
fn child(
    parent: HWND,
    cls: &str,
    name: &str,
    id: usize,
    style: u32,
    ex: u32,
    h: HINSTANCE,
) -> io::Result<HWND> {
    let obj = unsafe {
        CreateWindowExW(
            ex,
            w(cls).as_ptr(),
            w(name).as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            20,
            20,
            parent,
            id as HMENU,
            h,
            null(),
        )
    };
    if obj.is_null() {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        SendMessageW(
            obj,
            WM_SETFONT,
            GetStockObject(DEFAULT_GUI_FONT) as usize,
            1,
        );
    }
    Ok(obj)
}
struct Ui {
    root: HWND,
    up: HWND,
    open: HWND,
    copy: HWND,
    search: HWND,
    list: HWND,
    path: HWND,
    status: HWND,
    cwd: PathBuf,
    entries: Vec<Entry>,
    visible: Vec<usize>,
    capped: bool,
    skipped: usize,
    font: HFONT,
    font_dpi: u32,
}
impl Drop for Ui {
    fn drop(&mut self) {
        if !self.font.is_null() {
            unsafe {
                // If returning early while still open, detach font from the controls first.
                let stock = GetStockObject(DEFAULT_GUI_FONT) as usize;
                for h in self.controls() {
                    if IsWindow(h) != 0 {
                        SendMessageW(h, WM_SETFONT, stock, 0);
                    }
                }
                DeleteObject(self.font);
            }
        }
    }
}
impl Ui {
    fn controls(&self) -> [HWND; 7] {
        [
            self.up,
            self.open,
            self.copy,
            self.search,
            self.list,
            self.path,
            self.status,
        ]
    }
    fn set_dpi_font(&mut self, dpi: u32) {
        if self.font_dpi == dpi {
            return;
        }
        unsafe {
            let mut n: NONCLIENTMETRICSW = std::mem::zeroed();
            n.cbSize = std::mem::size_of_val(&n) as u32;
            if SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS,
                n.cbSize,
                (&raw mut n).cast(),
                0,
                dpi,
            ) == 0
            {
                return;
            }
            let font = CreateFontIndirectW(&n.lfMessageFont);
            if font.is_null() {
                return;
            }
            for h in self.controls() {
                SendMessageW(h, WM_SETFONT, font as usize, 1);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            self.font = font;
            self.font_dpi = dpi;
        }
    }
    fn layout(&mut self) {
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            if GetClientRect(self.root, &mut r) == 0 {
                return;
            }
            let dpi = GetDpiForWindow(self.root).clamp(96, 768) as i32;
            self.set_dpi_font(dpi as u32);
            let u = |n: i32| n * dpi / 96;
            let width = r.right;
            let height = r.bottom;
            let put = |h, x, y, w: i32, hh: i32| {
                MoveWindow(h, x, y, w.max(1), hh.max(1), 1);
            };
            put(self.path, u(10), u(6), (width - u(20)).max(1), u(22));
            put(self.up, u(8), u(32), u(55), u(27));
            put(self.open, u(68), u(32), u(60), u(27));
            put(self.copy, u(133), u(32), u(82), u(27));
            put(self.search, u(221), u(32), width - u(229), u(27));
            put(self.list, u(8), u(67), width - u(16), height - u(101));
            put(self.status, u(10), height - u(28), width - u(20), u(24));
        }
    }
    fn message(&self, s: &str) {
        unsafe {
            SetWindowTextW(self.status, w(s).as_ptr());
        }
    }
    fn refresh(&mut self) {
        let mut b = [0u16; 257];
        let len = unsafe { GetWindowTextW(self.search, b.as_mut_ptr(), b.len() as i32) };
        let q = String::from_utf16_lossy(&b[..len.max(0) as usize]);
        let filtered = matches(&self.entries, &q);
        self.visible.clear();
        let mut allocation_error = false;
        // Controls copy each input string synchronously. No backing model pointer is given to Win32.
        unsafe {
            SendMessageW(self.list, WM_SETREDRAW, 0, 0);
            SendMessageW(self.list, LB_RESETCONTENT, 0, 0);
            for i in filtered {
                let e = &self.entries[i];
                let tag = match e.kind {
                    Kind::Dir => "[DIR] ",
                    Kind::File => "          ",
                    Kind::Blocked => "[skip] ",
                };
                let s = w(&format!("{tag}{}", label(&e.name)));
                if SendMessageW(self.list, LB_ADDSTRING, 0, s.as_ptr() as isize) < 0 {
                    allocation_error = true;
                    break;
                }
                self.visible.push(i);
            }
            if !self.visible.is_empty() {
                SendMessageW(self.list, LB_SETCURSEL, 0, 0);
            }
            SendMessageW(self.list, WM_SETREDRAW, 1, 0);
            InvalidateRect(self.list, null(), 1);
            SetWindowTextW(self.path, w(&label(self.cwd.as_os_str())).as_ptr());
        }
        self.message(&format!(
            "{} / {} entries{}{}{}",
            self.visible.len(),
            self.entries.len(),
            if self.capped {
                " | first 4096 only"
            } else {
                ""
            },
            if self.skipped > 0 {
                " | some entries unavailable"
            } else {
                ""
            },
            if allocation_error {
                " | list control full"
            } else {
                ""
            }
        ));
    }
    fn enter(&mut self, next: PathBuf) -> io::Result<()> {
        let (entries, capped, skipped) = list_dir(&next)?;
        self.cwd = next;
        self.entries = entries;
        self.capped = capped;
        self.skipped = skipped;
        unsafe {
            SetWindowTextW(self.search, w("").as_ptr());
        }
        self.refresh();
        Ok(())
    }
    fn selected(&self) -> io::Result<(PathBuf, Kind)> {
        let idx = unsafe { SendMessageW(self.list, LB_GETCURSEL, 0, 0) };
        let &item = usize::try_from(idx)
            .ok()
            .and_then(|i| self.visible.get(i))
            .ok_or_else(|| err("Select an entry first."))?;
        let e = &self.entries[item];
        Ok((self.cwd.join(&e.name), e.kind))
    }
    fn activate(&mut self) -> io::Result<()> {
        let (p, k) = self.selected()?;
        let md = guard_local(&p)?;
        if k == Kind::Dir && md.is_dir() {
            return self.enter(p);
        }
        if k != Kind::File || !md.is_file() || !p.file_name().is_some_and(can_open) {
            return Err(err("Open is limited to recognized local documents, images and media. Copy path remains available."));
        }
        // Full validated path; no command string, parameters, shell interpreter, or elevation verb.
        let result = unsafe {
            ShellExecuteW(
                self.root,
                w("open").as_ptr(),
                wide(p.as_os_str()).as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        } as isize;
        if result <= 32 {
            return Err(err(&format!(
                "Windows could not open this file (association error {result})."
            )));
        }
        Ok(())
    }
    fn up(&mut self) -> io::Result<()> {
        if let Some(p) = self.cwd.parent() {
            self.enter(p.to_owned())?;
        }
        Ok(())
    }
    fn copy(&self) -> io::Result<()> {
        copy_path(self.root, &self.selected()?.0)?;
        self.message("Path copied to clipboard.");
        Ok(())
    }
    fn command(&mut self, wp: usize, lp: isize) -> io::Result<()> {
        let id = wp & 0xffff;
        let n = (wp >> 16) & 0xffff;
        let h = lp as HWND;
        match id {
            UP if h == self.up && n == 0 => self.up(),
            OPEN if h == self.open && n == 0 => self.activate(),
            COPY if h == self.copy && n == 0 => self.copy(),
            SEARCH if h == self.search && n == EN_CHANGE as usize => {
                self.refresh();
                Ok(())
            }
            LIST if h == self.list && n == LBN_DBLCLK as usize => self.activate(),
            _ => Ok(()),
        }
    }
}
pub fn run(start: Option<PathBuf>) -> io::Result<()> {
    let class = w(CLASS);
    let mname = w("Local\\LiteShell.Files.v01.Instance");
    // Keep the handle alive for the whole UI lifetime, even when other clients exit.
    let handle = unsafe { CreateMutexW(null(), 0, mname.as_ptr()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let dupe = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _mutex = Mutex(handle);
    if dupe {
        unsafe {
            let old = FindWindowW(class.as_ptr(), null());
            if !old.is_null() {
                if IsIconic(old) != 0 {
                    ShowWindow(old, SW_RESTORE);
                }
                SetForegroundWindow(old);
            }
        }
        return Ok(());
    }
    let first = match start {
        Some(p) => {
            if p.is_absolute() {
                p
            } else {
                if p.as_os_str().is_empty()
                    || !p.components().all(|c| {
                        matches!(c, Component::CurDir)
                            || matches!(c,Component::Normal(n) if ordinary(n))
                    })
                {
                    return Err(err(
                        "Use a normal relative path or an absolute local drive-letter path.",
                    ));
                }
                env::current_dir()?.join(p)
            }
        }
        None => [
            env::var_os("USERPROFILE").map(PathBuf::from),
            env::current_dir().ok(),
            Some(PathBuf::from("C:\\")),
        ]
        .into_iter()
        .flatten()
        .find(|p| guard_local(p).is_ok_and(|m| m.is_dir()))
        .ok_or_else(|| err("No accessible local initial directory."))?,
    };
    let hr = unsafe {
        CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    if hr < 0 {
        return Err(err(&format!("COM initialization failed ({hr:#x}).")));
    }
    let _com = Com;
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let instance = unsafe { GetModuleHandleW(null()) };
    if instance.is_null() {
        return Err(io::Error::last_os_error());
    }
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(proc),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: (COLOR_WINDOW + 1) as HBRUSH,
        lpszClassName: class.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { RegisterClassW(&wc) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let root = unsafe {
        CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.as_ptr(),
            w("Lite Files").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            760,
            490,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if root.is_null() {
        return Err(io::Error::last_os_error());
    }
    let _window = Window(root);
    let mut ui = Ui {
        root,
        up: child(root, "BUTTON", "Up", UP, WS_TABSTOP, 0, instance)?,
        open: child(root, "BUTTON", "Open", OPEN, WS_TABSTOP, 0, instance)?,
        copy: child(root, "BUTTON", "Copy path", COPY, WS_TABSTOP, 0, instance)?,
        search: child(
            root,
            "EDIT",
            "",
            SEARCH,
            WS_TABSTOP | ES_AUTOHSCROLL as u32,
            WS_EX_CLIENTEDGE,
            instance,
        )?,
        list: child(
            root,
            "LISTBOX",
            "",
            LIST,
            WS_TABSTOP | WS_VSCROLL | LBS_NOTIFY as u32 | LBS_NOINTEGRALHEIGHT as u32,
            WS_EX_CLIENTEDGE,
            instance,
        )?,
        path: child(root, "STATIC", "", 106, 0x80, 0, instance)?,
        status: child(root, "STATIC", "", 107, 0x80, 0, instance)?,
        cwd: PathBuf::new(),
        entries: Vec::new(),
        visible: Vec::new(),
        capped: false,
        skipped: 0,
        font: null_mut(),
        font_dpi: 0,
    };
    unsafe {
        SendMessageW(ui.search, 0x00c5, 256, 0);
        SendMessageW(
            ui.search,
            0x1501,
            1,
            w("Filter this folder (Ctrl+L)").as_ptr() as isize,
        );
    }
    ui.enter(first)?;
    ui.layout();
    unsafe {
        ShowWindow(root, SW_SHOWNORMAL);
        SetFocus(ui.list);
    }
    loop {
        let mut m: MSG = unsafe { std::mem::zeroed() };
        let result = unsafe { GetMessageW(&mut m, null_mut(), 0, 0) };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        if result == 0 {
            return Ok(());
        }
        if m.hwnd == root && m.message == LAYOUT {
            ui.layout();
            continue;
        }
        if m.hwnd == root && m.message == CMD {
            if let Err(e) = ui.command(m.wParam, m.lParam) {
                ui.message(&e.to_string());
            }
            continue;
        }
        if m.message == WM_KEYDOWN {
            let key = m.wParam as u16;
            let focus = unsafe { GetFocus() };
            let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
            if key == VK_TAB {
                let group = [ui.list, ui.up, ui.open, ui.copy, ui.search];
                let i = group.iter().position(|x| *x == focus).unwrap_or(0);
                let d = if unsafe { GetKeyState(VK_SHIFT as i32) } < 0 {
                    group.len() - 1
                } else {
                    1
                };
                unsafe {
                    SetFocus(group[(i + d) % group.len()]);
                }
                continue;
            }
            if ctrl && key == 0x4c {
                unsafe {
                    SetFocus(ui.search);
                }
                continue;
            }
            if key == VK_RETURN && focus == ui.search {
                unsafe {
                    SetFocus(ui.list);
                }
                continue;
            }
            let r = if focus == ui.list && key == VK_RETURN {
                Some(ui.activate())
            } else if focus == ui.list && key == VK_BACK {
                Some(ui.up())
            } else if ctrl && key == 0x43 && focus == ui.list {
                Some(ui.copy())
            } else if key == VK_F5 {
                Some(ui.enter(ui.cwd.clone()))
            } else {
                None
            };
            if let Some(r) = r {
                if let Err(e) = r {
                    ui.message(&e.to_string());
                }
                continue;
            }
        }
        unsafe {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}
