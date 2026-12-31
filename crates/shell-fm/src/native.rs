//! The main window owns all its child controls. WndProc posts only scalar
//! notifications; Rust state stays on the message-loop stack, not in HWND.
use super::model::*;
use super::search::{
    self, SearchHit, SearchLimits, SearchProgress, SearchSummary, SearchTask, StopReason,
};
#[path = "visual.rs"]
mod visual;
use std::{
    collections::VecDeque,
    env,
    ffi::OsStr,
    fs, io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDrives, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY,
        FILE_ATTRIBUTE_REPARSE_POINT,
    },
    System::{
        Com::*, DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*,
        SystemInformation::GetWindowsDirectoryW, Threading::CreateMutexW,
    },
    UI::{
        Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW,
        WindowsAndMessaging::*,
    },
};
const CLASS: &str = "LiteShell.Files.v01";
const LAYOUT: u32 = WM_APP + 17;
const CMD: u32 = WM_APP + 18;
const UP: usize = 101;
const OPEN: usize = 102;
const COPY: usize = 103;
const SEARCH: usize = 104;
const LIST: usize = 105;
const ADDRESS: usize = 106;
const BACK: usize = 108;
const FORWARD: usize = 109;
const DRIVE: usize = 110;
const GO: usize = 111;
const SORT: usize = 112;
const DIRECTION: usize = 113;
const SHOW_EXPLORER: usize = 121;
const PINS: usize = 116;
const REFRESH_BUTTON: usize = 123;
const MAX_PATH_CHARS: usize = 32767;
const APP_ICON_ID: usize = 101;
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

fn root_name(d: u8) -> PathBuf {
    PathBuf::from(format!("{}:\\", char::from(d)))
}
fn local_drives() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|i| mask & (1u32 << i) != 0)
        .map(|i| root_name(b'A' + i))
        .filter(|p| {
            matches!(
                unsafe { GetDriveTypeW(wide(p.as_os_str()).as_ptr()) },
                2 | 3 | 6
            )
        })
        .collect()
}

thread_local! {
    static UI_READY:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    static PROGRAMMATIC:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
fn ui_ready() -> bool {
    UI_READY.with(std::cell::Cell::get)
}
fn allow_events() -> bool {
    navigation_events_allowed(ui_ready(), PROGRAMMATIC.with(std::cell::Cell::get))
}
struct ProgrammaticEdit(bool);
impl ProgrammaticEdit {
    fn begin() -> Self {
        Self(PROGRAMMATIC.with(|f| f.replace(true)))
    }
}
impl Drop for ProgrammaticEdit {
    fn drop(&mut self) {
        PROGRAMMATIC.with(|f| f.set(self.0));
    }
}
fn read_text(h: HWND, max: usize) -> io::Result<std::ffi::OsString> {
    if unsafe { IsWindow(h) } == 0 || unsafe { IsWindowUnicode(h) } == 0 {
        return Err(err("Unicode edit control is not available."));
    }
    // These are our own Unicode EDIT controls on the UI thread. The count
    // is UTF-16 units; the length query can overestimate, so consume the
    // actual returned count, with bounds and nonempty-read validation.
    let n = unsafe { SendMessageW(h, WM_GETTEXTLENGTH, 0, 0) };
    let n = usize::try_from(n).map_err(|_| err("Cannot read edit length."))?;
    if n > max {
        return Err(err("Input is too long."));
    }
    let mut b = vec![0u16; n + 1];
    let got = unsafe { SendMessageW(h, WM_GETTEXT, b.len(), b.as_mut_ptr() as isize) };
    if got < 0 || got as usize > n || (n > 0 && got == 0) {
        return Err(err("Input could not be read."));
    }
    Ok(std::ffi::OsString::from_wide(&b[..got as usize]))
}
fn set_editor_text(h: HWND, value: &OsStr, max: usize) -> io::Result<()> {
    let text = wide(value);
    if text.len() > max + 1 || text[..text.len() - 1].contains(&0) {
        return Err(err("Invalid edit text length."));
    }
    let _guard = ProgrammaticEdit::begin();
    if read_text(h, max)?.as_os_str() == value {
        return Ok(());
    }
    if unsafe { SetWindowTextW(h, text.as_ptr()) } == 0 {
        return Err(err("Windows refused to set the edit text."));
    }
    if read_text(h, max)?.as_os_str() != value {
        return Err(err(
            "Edit text readback did not match the requested Unicode value.",
        ));
    }
    Ok(())
}
fn reset_address_caret(address: HWND) {
    unsafe {
        SendMessageW(address, EM_SETSEL, 0, 0);
        SendMessageW(address, EM_SCROLLCARET, 0, 0);
    }
}
fn resolve_path(base: &Path, p: PathBuf) -> io::Result<PathBuf> {
    match directory_form(p.as_os_str()).map_err(|s| err(&s))? {
        DirectoryForm::DriveAbsolute if p.is_absolute() => Ok(p),
        DirectoryForm::DriveAbsolute => Err(err(
            "Windows did not recognize the absolute drive-letter path.",
        )),
        DirectoryForm::Relative if !p.is_absolute() => Ok(base.join(p)),
        DirectoryForm::Relative => Err(err("Expected a relative local folder.")),
    }
}
fn fill_combo(h: HWND, items: &[String]) -> io::Result<()> {
    unsafe {
        SendMessageW(h, CB_RESETCONTENT, 0, 0);
        for value in items {
            let s = w(value);
            if SendMessageW(h, CB_ADDSTRING, 0, s.as_ptr() as isize) < 0 {
                return Err(err("Unable to populate selector."));
            }
        }
    }
    Ok(())
}
fn guard_local(path: &Path) -> io::Result<fs::Metadata> {
    if path.as_os_str().encode_wide().count() > MAX_PATH_CHARS {
        return Err(err("Path exceeds the supported UTF-16 length."));
    }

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

fn contextual<T>(r: io::Result<T>, what: &str) -> io::Result<T> {
    r.map_err(|e| io::Error::new(e.kind(), format!("{what}: {e}")))
}
#[cfg(feature = "favorites-config")]
fn read_favorites(p: PathBuf) -> io::Result<Vec<SavedFavorite>> {
    use std::io::Read;
    let path = if p.is_absolute() {
        p
    } else {
        resolve_path(&env::current_dir()?, p)?
    };
    let md = contextual(guard_local(&path), "Cannot access favorites TOML")?;
    if !md.is_file() {
        return Err(err("Favorites TOML must be a regular local file."));
    }
    if md.len() > FAVORITES_CONFIG_CAP as u64 {
        return Err(err("Favorites TOML exceeds 16 KiB."));
    }
    let mut bytes = Vec::new();
    contextual(
        fs::File::open(&path).and_then(|f| {
            f.take((FAVORITES_CONFIG_CAP + 1) as u64)
                .read_to_end(&mut bytes)
        }),
        "Cannot read favorites TOML",
    )?;
    if bytes.len() > FAVORITES_CONFIG_CAP {
        return Err(err("Favorites TOML exceeds 16 KiB."));
    }
    let s = std::str::from_utf8(&bytes).map_err(|_| err("Favorites TOML must be UTF-8."))?;
    let saved = parse_saved_favorites(s).map_err(|s| err(&s))?;
    // Strict explicit opt-in: every configured entry must be a local
    // accessible ordinary directory at startup; never follow a reparse path.
    for (i, f) in saved.iter().enumerate() {
        let context = format!("Cannot load saved favorite #{}", i + 1);
        if !contextual(guard_local(&f.path), &context)?.is_dir() {
            return Err(err(&format!("{context}: not a directory.")));
        }
    }
    Ok(saved)
}
#[cfg(not(feature = "favorites-config"))]
fn read_favorites(_p: PathBuf) -> io::Result<Vec<SavedFavorite>> {
    Err(err("This build omits favorites-config."))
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
        let (kind, size, modified) = if !ordinary(&name) {
            (Kind::Blocked, None, None)
        } else {
            match e.metadata() {
                Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                    (Kind::Blocked, None, None)
                }
                Ok(m) if m.is_dir() => (Kind::Dir, None, m.modified().ok()),
                Ok(m) if m.is_file() => (Kind::File, Some(m.len()), m.modified().ok()),
                _ => (Kind::Blocked, None, None),
            }
        };
        result.push(Entry::new(name, kind, size, modified));
    }
    Ok((result, capped, skipped))
}

/// Explicit system image only; never resolve explorer.exe via PATH or a user
/// environment variable. No shell interpreter or general raw argument input.
fn show_selection_in_explorer(path: &Path, expected: Kind) -> io::Result<()> {
    let fragment = explorer_select_fragment(path.as_os_str()).map_err(|e| err(&e))?;
    let md = contextual(guard_local(path), "Cannot show selected entry")?;
    if !(expected == Kind::Dir && md.is_dir() || expected == Kind::File && md.is_file()) {
        return Err(err(
            "Selection changed or is unavailable; refresh the list.",
        ));
    }
    let mut buf = [0u16; 1024];
    let n = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 {
        return Err(io::Error::last_os_error());
    }
    if n >= buf.len() {
        return Err(err("System Windows directory path was too long."));
    }
    let windows = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    let exe = windows.join("explorer.exe");
    if !contextual(guard_local(&exe), "Cannot validate system explorer.exe")?.is_file() {
        return Err(err("System explorer.exe is unavailable."));
    }
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    // Exactly the fixed Explorer-specific /select,"path" grammar is required.
    // The helper has validated the absolute path and all delimiters, and the
    // original selected object was independently revalidated above. This is
    // the sole constrained raw application argument, never a shell command.
    contextual(
        Command::new(&exe)
            .raw_arg(fragment)
            .current_dir(&windows)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn(),
        "Cannot start system Explorer",
    )?;
    // Drop the independent child handle; never wait on the FM UI loop.
    Ok(())
}
fn copy_text(owner: HWND, text: &OsStr) -> io::Result<()> {
    let src = wide(text);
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

thread_local! {static LIST_EPOCH:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
const LIST_SELECTION: u32 = WM_APP + 19;
const LIST_ACTIVATE: u32 = WM_APP + 20;
const LIST_COLUMN: u32 = WM_APP + 21;
fn list_epoch() -> usize {
    LIST_EPOCH.with(std::cell::Cell::get)
}
fn bump_list_epoch() {
    LIST_EPOCH.with(|e| e.set(e.get().wrapping_add(1)));
}
unsafe fn list_notify(root: HWND, lp: LPARAM) -> Option<LRESULT> {
    if lp == 0 {
        return None;
    }
    // WM_NOTIFY is synchronous. Only scalar copies are posted; no borrowed
    // notification or mutable UI state crosses a Win32 callback.
    let hdr = unsafe { &*(lp as *const NMHDR) };
    if hdr.idFrom != LIST
        || unsafe { GetParent(hdr.hwndFrom) } != root
        || unsafe { GetDlgCtrlID(hdr.hwndFrom) } != LIST as i32
    {
        return None;
    }
    let epoch = list_epoch();
    unsafe {
        match hdr.code {
            LVN_ITEMCHANGED => {
                let n = &*(lp as *const NMLISTVIEW);
                if n.uChanged & LVIF_STATE != 0 && (n.uNewState ^ n.uOldState) & LVIS_SELECTED != 0
                {
                    PostMessageW(root, LIST_SELECTION, epoch, 0);
                }
                Some(0)
            }
            NM_DBLCLK => {
                let n = &*(lp as *const NMITEMACTIVATE);
                if n.iItem >= 0 {
                    PostMessageW(root, LIST_ACTIVATE, n.iItem as usize, epoch as isize);
                }
                Some(0)
            }
            LVN_COLUMNCLICK => {
                let n = &*(lp as *const NMLISTVIEW);
                if (0..3).contains(&n.iSubItem) {
                    PostMessageW(root, LIST_COLUMN, n.iSubItem as usize, epoch as isize);
                }
                Some(0)
            }
            _ => None,
        }
    }
}
fn init_report(list: HWND) -> io::Result<HWND> {
    let styles = LVS_EX_DOUBLEBUFFER | LVS_EX_FULLROWSELECT;
    unsafe {
        SendMessageW(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            styles as usize,
            styles as isize,
        );
        SendMessageW(list, LVM_SETUNICODEFORMAT, 1, 0);
    }
    for (i, title) in ["Name", "Size", "Modified UTC"].into_iter().enumerate() {
        let mut text = w(title);
        let col = LVCOLUMNW {
            mask: LVCF_FMT | LVCF_TEXT | LVCF_WIDTH | LVCF_SUBITEM,
            fmt: if i == 1 { LVCFMT_RIGHT } else { LVCFMT_LEFT },
            cx: if i == 0 { 300 } else { 120 },
            pszText: text.as_mut_ptr(),
            iSubItem: i as i32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { SendMessageW(list, LVM_INSERTCOLUMNW, i, &col as *const _ as isize) } < 0 {
            return Err(err("Cannot create report column."));
        }
    }
    visual::attach_list(list)
}
fn append_report_row(list: HWND, row: usize, cells: [String; 3], image: i32) -> bool {
    for (col, cell) in cells.into_iter().enumerate() {
        let mut b = w(&cell);
        let item = LVITEMW {
            mask: LVIF_TEXT | if col == 0 { LVIF_IMAGE } else { 0 },
            iImage: image,
            iItem: row as i32,
            iSubItem: col as i32,
            pszText: b.as_mut_ptr(),
            ..unsafe { std::mem::zeroed() }
        };
        if col == 0 {
            let actual =
                unsafe { SendMessageW(list, LVM_INSERTITEMW, 0, &item as *const _ as isize) };
            if actual != row as isize {
                if actual >= 0 {
                    unsafe {
                        SendMessageW(list, LVM_DELETEITEM, actual as usize, 0);
                    }
                }
                return false;
            }
        } else if unsafe { SendMessageW(list, LVM_SETITEMTEXTW, row, &item as *const _ as isize) }
            == 0
        {
            unsafe {
                SendMessageW(list, LVM_DELETEITEM, row, 0);
            }
            return false;
        }
    }
    true
}
unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(result) = unsafe { visual::message(h, m, wp, lp) } {
        return result;
    }
    if m == WM_NOTIFY && allow_events() {
        if let Some(result) = unsafe { list_notify(h, lp) } {
            return result;
        }
    }
    // No mutable UI state enters the synchronous OS callback.
    unsafe {
        match m {
            WM_SIZE => {
                if ui_ready() {
                    PostMessageW(h, LAYOUT, 0, 0);
                }
                0
            }
            WM_COMMAND => {
                if allow_events() {
                    PostMessageW(h, CMD, wp, lp);
                }
                0
            }
            WM_DPICHANGED => {
                // Re-layout owned controls using GetDpiForWindow. Do not spin up a
                // renderer or dereference transient window-message pointers.
                if ui_ready() {
                    PostMessageW(h, LAYOUT, 0, 0);
                }
                0
            }
            // Preserve native WM_CLOSE/DestroyWindow behavior, including
            // nested menu loops. Ui::drop cancels/detaches the worker as soon
            // as the main window teardown exits the pump.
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
            WS_CHILD
                | WS_VISIBLE
                | style
                | if cls == "BUTTON" {
                    BS_OWNERDRAW as u32
                } else {
                    0
                },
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
    visual::untheme(obj);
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

fn make_font(root: HWND, dpi: u32) -> HFONT {
    fn create(face: &str, dpi: u32) -> HFONT {
        let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
        lf.lfHeight = -(((10 * dpi + 36) / 72) as i32);
        lf.lfWeight = 400;
        lf.lfCharSet = DEFAULT_CHARSET;
        lf.lfQuality = CLEARTYPE_QUALITY;
        for (dst, ch) in lf.lfFaceName.iter_mut().zip(face.encode_utf16().take(31)) {
            *dst = ch;
        }
        unsafe { CreateFontIndirectW(&lf) }
    }
    let candidate = create("Segoe UI Variable Text", dpi);
    if !candidate.is_null() {
        let dc = unsafe { GetDC(root) };
        if !dc.is_null() {
            let old = unsafe { SelectObject(dc, candidate) };
            let mut name = [0u16; 64];
            let n = unsafe { GetTextFaceW(dc, name.len() as i32, name.as_mut_ptr()) };
            if !old.is_null() && old as isize != -1 {
                unsafe {
                    SelectObject(dc, old);
                }
            }
            unsafe {
                ReleaseDC(root, dc);
            }
            let len = name.iter().position(|n| *n == 0).unwrap_or(name.len());
            if n > 0
                && String::from_utf16_lossy(&name[..len])
                    .to_ascii_lowercase()
                    .starts_with("segoe ui variable")
            {
                return candidate;
            }
        }
        unsafe {
            DeleteObject(candidate);
        }
    }
    let fallback = create("Segoe UI", dpi);
    if !fallback.is_null() {
        return fallback;
    }
    let mut n: NONCLIENTMETRICSW = unsafe { std::mem::zeroed() };
    n.cbSize = std::mem::size_of_val(&n) as u32;
    if unsafe {
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            n.cbSize,
            (&raw mut n).cast(),
            0,
            dpi,
        )
    } == 0
    {
        return null_mut();
    }
    unsafe { CreateFontIndirectW(&n.lfMessageFont) }
}

struct Popup(HMENU);
impl Popup {
    fn new() -> io::Result<Self> {
        let h = unsafe { CreatePopupMenu() };
        if h.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(h))
        }
    }
    fn item(&self, id: usize, title: &str, enabled: bool, checked: bool) -> io::Result<()> {
        let title = w(title);
        let mut flags = MF_STRING;
        if !enabled {
            flags |= MF_GRAYED;
        }
        if checked {
            flags |= MF_CHECKED;
        }
        if unsafe { AppendMenuW(self.0, flags, id, title.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    fn divider(&self) -> io::Result<()> {
        if unsafe { AppendMenuW(self.0, MF_SEPARATOR, 0, null()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    fn select(&self, root: HWND, button: HWND) -> io::Result<Option<usize>> {
        let mut r: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetWindowRect(button, &mut r) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // Native modal menu owns its own keyboard/selection loop. Only a
        // returned command ID is used after the menu closes.
        let id = unsafe {
            TrackPopupMenu(
                self.0,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN | TPM_TOPALIGN,
                r.left,
                r.bottom,
                0,
                root,
                null(),
            )
        };
        Ok((id > 0).then_some(id as usize))
    }
}
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}
fn menu_path(path: &Path) -> String {
    let text = label(path.as_os_str());
    let mut shortened = text.chars().take(72).collect::<String>();
    if text.chars().count() > 72 {
        shortened.push('…');
    }
    shortened.replace('&', "&&")
}

const SEARCH_TIMER_ID: usize = 0x4D33;
const SEARCH_TICK_MS: u32 = 100;
const SEARCH_ROWS_PER_TICK: usize = 32;
const SEARCH_UI_RESULT_CAP: usize = 500;
struct DeepResult {
    // The relative PathBuf is the only authority for actions. Entry.name is
    // just the relative display/sort key, not parsed back from ListView.
    relative: PathBuf,
    entry: Entry,
}
impl DeepResult {
    fn from_hit(hit: SearchHit) -> Option<Self> {
        let rel = hit.relative_path;
        if !safe_search_relative(rel.as_os_str())
            || rel.is_absolute()
            || !rel
                .components()
                .all(|c| matches!(c,Component::Normal(n) if ordinary(n)))
            || hit.kind == Kind::Blocked
        {
            return None;
        }
        let entry = Entry::new(rel.as_os_str().to_owned(), hit.kind, hit.size, hit.modified);
        Some(Self {
            relative: rel,
            entry,
        })
    }
}
struct DeepView {
    generation: u64,
    root: PathBuf,
    results: Vec<DeepResult>,
    pending: VecDeque<SearchHit>,
    progress: SearchProgress,
    completion: Option<String>,
    finished: bool,
    explicitly_sorted: bool,
    ui_skipped: u64,
}
fn search_validate(path: &Path) -> io::Result<()> {
    guard_local(path).map(|_| ())
}
fn completion_text(summary: &SearchSummary) -> String {
    match summary.reason {
        StopReason::Complete if summary.progress.skipped > 0 || summary.progress.errors > 0 => {
            "Finished (partial: skips/errors)".into()
        }
        StopReason::Complete => "Complete".into(),
        StopReason::Cancelled => "Cancelled (partial)".into(),
        StopReason::Limited => {
            let f = &summary.limits_hit;
            let mut limits = Vec::new();
            for (hit, name) in [
                (f.depth, "depth"),
                (f.visited, "visit"),
                (f.results, "result"),
                (f.path_bytes, "path"),
                (f.total_path_bytes, "path budget"),
                (f.stack, "queue"),
            ] {
                if hit {
                    limits.push(name);
                }
            }
            let reason = if limits.is_empty() {
                "Limited (partial)".into()
            } else {
                format!("Limited: {}", limits.join("/"))
            };
            if summary.progress.policy_skipped > 0 {
                format!(
                    "{reason}; {} system dirs skipped",
                    summary.progress.policy_skipped
                )
            } else {
                reason
            }
        }
        StopReason::RootRejected | StopReason::IoError | StopReason::WorkerFailed => {
            let prefix = match summary.reason {
                StopReason::RootRejected => "Root rejected",
                StopReason::IoError => "I/O stopped (partial)",
                _ => "Worker failed (partial)",
            };
            if let Some(e) = summary.error.as_deref() {
                format!(
                    "{prefix}: {}",
                    label(OsStr::new(e)).chars().take(60).collect::<String>()
                )
            } else {
                prefix.into()
            }
        }
    }
}
struct Ui {
    root: HWND,
    up: HWND,
    open: HWND,
    copy: HWND,
    show_explorer: HWND,
    selected_details: Option<(usize, SelectedDetails)>,
    pins: Pins,
    saved: Vec<SavedFavorite>,
    search: HWND,
    list: HWND,
    path: HWND,
    status: HWND,
    back: HWND,
    forward: HWND,
    drive: HWND,
    go: HWND,
    sort_button: HWND,
    refresh_button: HWND,
    favorites_button: HWND,
    direction: HWND,
    header: HWND,
    drives: Vec<PathBuf>,
    history: History,
    sort: Sort,
    cwd: PathBuf,
    entries: Vec<Entry>,
    visible: Vec<usize>,
    capped: bool,
    skipped: usize,
    font: HFONT,
    font_dpi: u32,
    images: Option<visual::SmallImages>,
    images_dpi: u32,
    small: bool,
    list_error: bool,
    address_sync_failed: bool,
    deep: Option<DeepView>,
    search_task: Option<SearchTask>,
    search_generation: u64,
}
impl Drop for Ui {
    fn drop(&mut self) {
        self.stop_deep(false);
        // LVS_SHAREIMAGELISTS makes ownership fully ours; detach before drop.
        if let Some(images) = self.images.as_ref() {
            unsafe {
                if IsWindow(self.list) != 0 {
                    SendMessageW(self.list, LVM_SETIMAGELIST, LVSIL_SMALL as usize, 0);
                    if SendMessageW(self.list, LVM_GETIMAGELIST, LVSIL_SMALL as usize, 0)
                        == images.handle()
                    {
                        DestroyWindow(self.list);
                    }
                }
            }
        }
        if self.images.as_ref().is_some_and(|images| unsafe {
            IsWindow(self.list) != 0
                && SendMessageW(self.list, LVM_GETIMAGELIST, LVSIL_SMALL as usize, 0)
                    == images.handle()
        }) {
            // Unexpected OS teardown failure: don't free an image list still
            // referenced by a live control. Its process resources are reclaimed on exit.
            std::mem::forget(self.images.take());
        }
        if !self.font.is_null() {
            unsafe {
                let stock = GetStockObject(DEFAULT_GUI_FONT) as usize;
                for h in self.controls() {
                    if IsWindow(h) != 0 {
                        SendMessageW(h, WM_SETFONT, stock, 0);
                    }
                }
                if IsWindow(self.header) != 0 {
                    SendMessageW(self.header, WM_SETFONT, stock, 0);
                }
                DeleteObject(self.font);
            }
        }
    }
}
impl Ui {
    fn first_row(&self) -> [HWND; 7] {
        [
            self.back,
            self.forward,
            self.up,
            self.drive,
            self.path,
            self.go,
            self.search,
        ]
    }
    fn second_row(&self) -> [HWND; 7] {
        [
            self.open,
            self.show_explorer,
            self.copy,
            self.sort_button,
            self.direction,
            self.refresh_button,
            self.favorites_button,
        ]
    }
    fn controls(&self) -> [HWND; 16] {
        [
            self.back,
            self.forward,
            self.up,
            self.drive,
            self.path,
            self.go,
            self.search,
            self.open,
            self.show_explorer,
            self.copy,
            self.sort_button,
            self.direction,
            self.refresh_button,
            self.favorites_button,
            self.list,
            self.status,
        ]
    }
    fn set_dpi_images(&mut self, dpi: u32) {
        if self.images_dpi == dpi {
            return;
        }
        self.images_dpi = dpi;
        if let Ok(images) = visual::SmallImages::new(dpi) {
            unsafe {
                SendMessageW(
                    self.list,
                    LVM_SETIMAGELIST,
                    LVSIL_SMALL as usize,
                    images.handle(),
                );
            }
            if unsafe { SendMessageW(self.list, LVM_GETIMAGELIST, LVSIL_SMALL as usize, 0) }
                == images.handle()
            {
                self.images = Some(images);
            }
        }
    }
    fn set_dpi_font(&mut self, dpi: u32) {
        if self.font_dpi == dpi {
            return;
        }
        let font = make_font(self.root, dpi);
        if font.is_null() {
            return;
        }
        unsafe {
            for h in self.controls() {
                SendMessageW(h, WM_SETFONT, font as usize, 1);
            }
            SendMessageW(self.header, WM_SETFONT, font as usize, 1);
            {
                let combo = self.drive;
                let height = (22 * dpi / 96) as isize;
                SendMessageW(combo, CB_SETITEMHEIGHT, usize::MAX, height);
                SendMessageW(combo, CB_SETITEMHEIGHT, 0, height);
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
            let dpi = GetDpiForWindow(self.root).clamp(96, 768);
            self.set_dpi_font(dpi);
            self.set_dpi_images(dpi);
            let layout = fm_layout(r.right, r.bottom, dpi);
            let too_small = layout.is_none();
            if too_small != self.small {
                self.small = too_small;
                for h in self.controls() {
                    if h != self.status {
                        ShowWindow(h, if too_small { SW_HIDE } else { SW_SHOWNA });
                    }
                }
            }
            let Some(l) = layout else {
                visual::set_input_frames(self.root, [None; 3]);
                MoveWindow(
                    self.status,
                    8,
                    8,
                    (r.right - 16).max(1),
                    (r.bottom - 16).max(1),
                    1,
                );
                self.message("Enlarge this window to display files.");
                return;
            };
            let place = |h: HWND, b: BoxRect| {
                MoveWindow(h, b.x, b.y, b.w.max(1), b.h.max(1), 1);
            };
            let edge = (dpi as i32 / 96).max(1);
            let inset = (3 * dpi as i32 / 96).max(edge);
            let mut frames = [None; 3];
            for (h, b) in self.first_row().into_iter().zip(l.first) {
                if h == self.drive || h == self.path || h == self.search {
                    let i = if h == self.drive {
                        0
                    } else if h == self.path {
                        1
                    } else {
                        2
                    };
                    frames[i] = Some(visual::InputFrame {
                        hwnd: h,
                        rect: RECT {
                            left: b.x,
                            top: b.y,
                            right: b.x + b.w,
                            bottom: b.y + b.h,
                        },
                    });
                    if h == self.drive {
                        MoveWindow(
                            h,
                            b.x + edge,
                            b.y + edge,
                            (b.w - 2 * edge).max(1),
                            220 * dpi as i32 / 96,
                            1,
                        );
                    } else {
                        MoveWindow(
                            h,
                            b.x + inset,
                            b.y + inset,
                            (b.w - 2 * inset).max(1),
                            (b.h - 2 * inset).max(1),
                            1,
                        );
                    }
                } else {
                    place(h, b);
                }
            }
            visual::set_input_frames(self.root, frames);
            for (h, b) in self.second_row().into_iter().zip(l.second) {
                place(h, b);
            }
            SetWindowTextW(
                self.show_explorer,
                w(if l.compact {
                    "Reveal"
                } else {
                    "Show in Explorer"
                })
                .as_ptr(),
            );
            SetWindowTextW(
                self.copy,
                w(if l.compact { "Copy" } else { "Copy ▾" }).as_ptr(),
            );
            SetWindowTextW(
                self.sort_button,
                w(if l.compact { "Sort" } else { "Sort ▾" }).as_ptr(),
            );
            SetWindowTextW(
                self.favorites_button,
                w(if l.compact { "Pins" } else { "Favorites ▾" }).as_ptr(),
            );
            place(self.list, l.list);
            place(self.status, l.status);
            for (col, cx) in l.columns.into_iter().enumerate() {
                SendMessageW(self.list, LVM_SETCOLUMNWIDTH, col, cx as isize);
            }
            self.status(self.list_error);
        }
    }
    fn message(&self, s: &str) {
        unsafe {
            let message = if self.small {
                "Enlarge this window to display the file browser."
            } else {
                s
            };
            SetWindowTextW(self.status, w(message).as_ptr());
        }
    }
    fn set_history_buttons(&self) {
        unsafe {
            EnableWindow(
                self.back,
                i32::from(self.history.peek(Travel::Back).is_some()),
            );
            EnableWindow(
                self.forward,
                i32::from(self.history.peek(Travel::Forward).is_some()),
            );
            EnableWindow(self.up, i32::from(self.cwd.parent().is_some()));
        }
    }
    fn sync_drive(&self) {
        let _guard = ProgrammaticEdit::begin();
        let root = self.cwd.components().next().and_then(|c| match c {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(d) => Some(root_name(d)),
                _ => None,
            },
            _ => None,
        });
        let index = root.and_then(|p| self.drives.iter().position(|d| d == &p));
        unsafe {
            SendMessageW(self.drive, CB_SETCURSEL, index.unwrap_or(usize::MAX), 0);
        }
    }
    fn reload_drives(&mut self) -> io::Result<()> {
        let _guard = ProgrammaticEdit::begin();
        let drives = local_drives();
        let names: Vec<_> = drives
            .iter()
            .map(|d| d.to_string_lossy().into_owned())
            .collect();
        self.drives.clear();
        fill_combo(self.drive, &names)?;
        self.drives = drives;
        self.sync_drive();
        Ok(())
    }

    fn copy_menu(&self) -> io::Result<()> {
        let m = Popup::new()?;
        let enabled = self.selected_index().is_some();
        m.item(1, "Copy path (Ctrl+C)", enabled, false)?;
        m.item(2, "Copy name (Ctrl+Shift+C)", enabled, false)?;
        match m.select(self.root, self.copy)? {
            Some(1) => self.copy(),
            Some(2) => self.copy_name(),
            _ => Ok(()),
        }
    }
    fn search_running(&self) -> bool {
        self.deep.as_ref().is_some_and(|d| !d.finished)
    }
    fn discovery_order(&self) -> bool {
        self.deep.as_ref().is_some_and(|d| !d.explicitly_sorted)
    }
    fn sort_menu(&mut self) -> io::Result<()> {
        if self.search_running() {
            return Err(err("Deep Search is streaming. Sort after it finishes."));
        }
        let discovery = self.discovery_order();
        let m = Popup::new()?;
        for (i, k, title) in [
            (1, SortKey::Name, "Name"),
            (2, SortKey::Size, "Size"),
            (3, SortKey::Modified, "Modified UTC"),
        ] {
            m.item(i, title, true, !discovery && self.sort.key == k)?;
        }
        let k = match m.select(self.root, self.sort_button)? {
            Some(1) => SortKey::Name,
            Some(2) => SortKey::Size,
            Some(3) => SortKey::Modified,
            _ => return Ok(()),
        };
        if discovery || self.sort.key != k {
            self.sort = Sort {
                key: k,
                descending: false,
            };
            self.resort();
        }
        Ok(())
    }
    fn pin_here(&mut self) -> io::Result<()> {
        if !contextual(guard_local(&self.cwd), "Cannot pin directory")?.is_dir() {
            return Err(err("Cannot pin: current directory no longer exists."));
        }
        if self.saved.iter().any(|f| f.path == self.cwd) {
            self.message("Already in saved favorites (read-only).");
            return Ok(());
        }
        let result = self.pins.add(self.cwd.clone());
        self.message(match result {
            PinResult::Added => "Pinned for this session only.",
            PinResult::Duplicate => "Current folder is already pinned.",
            PinResult::Full => "12 session pins maximum; remove one first.",
        });
        Ok(())
    }
    fn favorites_menu(&mut self) -> io::Result<()> {
        let m = Popup::new()?;
        m.item(1, "Pin current folder (session)", true, false)?;
        if !self.saved.is_empty() || !self.pins.paths().is_empty() {
            m.divider()?;
        }
        for (i, f) in self.saved.iter().enumerate() {
            let name = f
                .label
                .as_deref()
                .map(|s| s.replace('&', "&&"))
                .unwrap_or_default();
            m.item(
                100 + i,
                &format!("Saved {} · {} {}", i + 1, name, menu_path(&f.path)),
                true,
                false,
            )?;
        }
        for (i, p) in self.pins.paths().iter().enumerate() {
            m.item(
                100 + self.saved.len() + i,
                &format!("Session {} · {}", i + 1, menu_path(p)),
                true,
                false,
            )?;
        }
        if !self.pins.paths().is_empty() {
            m.divider()?;
            for (i, p) in self.pins.paths().iter().enumerate() {
                m.item(
                    1000 + i,
                    &format!("Remove session {} · {}", i + 1, menu_path(p)),
                    true,
                    false,
                )?;
            }
        }
        match m.select(self.root, self.favorites_button)? {
            Some(1) => self.pin_here(),
            Some(id) if (100..1000).contains(&id) => {
                let row = pin_row(id - 100, self.saved.len(), self.pins.paths().len())
                    .ok_or_else(|| err("Favorite no longer available."))?;
                let path = match row {
                    PinRow::Saved(i) => self.saved[i].path.clone(),
                    PinRow::Session(i) => self.pins.paths()[i].clone(),
                };
                contextual(self.enter(path), "Cannot open favorite/pin")
            }
            Some(id) if id >= 1000 => {
                if self.pins.remove(id - 1000) {
                    self.message("Session pin removed. No files changed.");
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn reload(&mut self) -> io::Result<()> {
        self.stop_deep(true);
        self.reload_drives()
            .and_then(|_| self.enter(self.cwd.clone()))
    }

    fn active_len(&self) -> usize {
        self.deep
            .as_ref()
            .map_or(self.entries.len(), |d| d.results.len())
    }
    fn active_entry(&self, i: usize) -> Option<&Entry> {
        if let Some(d) = self.deep.as_ref() {
            d.results.get(i).map(|r| &r.entry)
        } else {
            self.entries.get(i)
        }
    }
    fn active_path(&self, i: usize) -> io::Result<(PathBuf, Kind)> {
        if let Some(d) = self.deep.as_ref() {
            if !search_event_current(Some(d.generation), self.search_generation, d.generation)
                || d.root != self.cwd
            {
                return Err(err("Search results no longer belong to this folder."));
            }
            let row = d
                .results
                .get(i)
                .ok_or_else(|| err("Search result no longer available."))?;
            let relative = &row.relative;
            if !safe_search_relative(relative.as_os_str())
                || relative.is_absolute()
                || !relative
                    .components()
                    .all(|c| matches!(c,Component::Normal(n) if ordinary(n)))
            {
                return Err(err("Unsafe relative search result."));
            }
            let full = d.root.join(relative);
            if full == d.root || !full.starts_with(&d.root) {
                return Err(err("Search result is outside the local search root."));
            }
            Ok((full, row.entry.kind))
        } else {
            let e = self
                .entries
                .get(i)
                .ok_or_else(|| err("Selection is no longer available."))?;
            Ok((self.cwd.join(&e.name), e.kind))
        }
    }
    fn display_cells(&self, i: usize) -> Option<([String; 3], i32)> {
        self.active_entry(i)
            .map(|e| (view_cells(e), entry_icon(e.kind)))
    }
    fn set_report_scope(&self, deep: bool) {
        visual::set_deep_scope(deep);
        unsafe {
            EnableWindow(self.sort_button, (!deep) as i32);
            EnableWindow(self.direction, (!deep) as i32);
            SetWindowTextW(
                self.direction,
                w(if deep {
                    "BFS"
                } else {
                    direction_text(self.sort)
                })
                .as_ptr(),
            );
        }
        let mut title = w(if deep { "Relative path" } else { "Name" });
        let col = LVCOLUMNW {
            mask: LVCF_TEXT,
            pszText: title.as_mut_ptr(),
            ..unsafe { std::mem::zeroed() }
        };
        unsafe {
            SendMessageW(self.list, LVM_SETCOLUMNW, 0, &col as *const _ as isize);
            SetWindowTextW(
                self.root,
                w(if deep {
                    "Lite Files - Deep Search (running)"
                } else {
                    "Lite Files"
                })
                .as_ptr(),
            );
        }
    }
    fn stop_deep(&mut self, restore: bool) {
        // Engine's global permit remains held by the detached worker until
        // it actually returns, including on cancellation/error. Releasing
        // our handle never joins or permits a second live scanner.
        if let Some(task) = self.search_task.take() {
            task.cancel();
            drop(task);
        }
        unsafe {
            if IsWindow(self.root) != 0 {
                KillTimer(self.root, SEARCH_TIMER_ID);
            }
        }
        self.search_generation = self.search_generation.wrapping_add(1);
        if self.deep.take().is_some() {
            self.selected_details = None;
            self.visible.clear();
            bump_list_epoch();
            if restore {
                self.set_report_scope(false);
                self.refresh();
            }
        }
    }
    fn start_deep(&mut self) -> io::Result<()> {
        if self.address_sync_failed {
            return Err(err("Restore the current address before Deep Search."));
        }
        let query = read_text(self.search, 256)?.to_string_lossy().into_owned();
        if query.trim().is_empty() {
            return Err(err(
                "Type a nonempty filter, then press Enter for Deep Search.",
            ));
        }
        if directory_form(self.cwd.as_os_str()).ok() != Some(DirectoryForm::DriveAbsolute) {
            return Err(err(
                "Deep Search requires an absolute local drive-letter folder or root.",
            ));
        }
        if self.search_task.as_ref().is_some_and(|t| !t.is_finished()) {
            let already = self.deep.as_ref().is_some_and(|d| !d.finished);
            return Err(err(if already {
                "Deep Search is running; Esc or a filter change cancels it."
            } else {
                "Previous search is still stopping (I/O in flight). Try Enter again after it finishes."
            }));
        }
        let generation = self.search_generation.wrapping_add(1);
        let root = self.cwd.clone();
        // All filesystem traversal/revalidation happens in the worker. The
        // callback is the same guarded local-path policy used for actions.
        let task=search::start(generation,root.clone(),query,SearchLimits::default(),search_validate)
            .map_err(|e|if e.kind()==io::ErrorKind::WouldBlock{
                err("Previous Deep Search is still stopping (I/O in flight). Press Enter again after it finishes.")
            }else{e})?;
        // A successful new start replaces the old view directly, rather than
        // rebuilding the shallow directory before clearing it again.
        // If start returned Busy/error the previous view remains intact.
        self.stop_deep(false);
        self.search_generation = generation;
        if unsafe { SetTimer(self.root, SEARCH_TIMER_ID, SEARCH_TICK_MS, None) } == 0 {
            task.cancel();
            drop(task);
            self.set_report_scope(false);
            self.refresh();
            return Err(err("Cannot start Deep Search polling timer."));
        }
        self.search_task = Some(task);
        self.deep = Some(DeepView {
            generation,
            root,
            results: Vec::new(),
            pending: VecDeque::new(),
            progress: SearchProgress::default(),
            completion: None,
            finished: false,
            explicitly_sorted: false,
            ui_skipped: 0,
        });
        self.set_report_scope(true);
        self.refresh();
        Ok(())
    }
    fn append_deep_batch(&mut self, hits: Vec<SearchHit>) {
        let mut indices = Vec::new();
        if let Some(d) = self.deep.as_mut() {
            for hit in hits {
                if d.results.len() >= SEARCH_UI_RESULT_CAP {
                    d.ui_skipped = d.ui_skipped.saturating_add(1);
                    continue;
                }
                if let Some(row) = DeepResult::from_hit(hit) {
                    indices.push(d.results.len());
                    d.results.push(row);
                } else {
                    d.ui_skipped = d.ui_skipped.saturating_add(1);
                }
            }
        }
        if self.address_sync_failed || self.list_error {
            return;
        }
        if indices.is_empty() {
            return;
        }
        unsafe {
            SendMessageW(self.list, WM_SETREDRAW, 0, 0);
            if SendMessageW(self.list, LVM_GETITEMCOUNT, 0, 0) != self.visible.len() as isize {
                self.list_error = true;
            }
        }
        if !self.list_error {
            for i in indices {
                let Some((cells, icon)) = self.display_cells(i) else {
                    self.list_error = true;
                    break;
                };
                // Append-only during traversal: existing indices keep identity.
                if !append_report_row(self.list, self.visible.len(), cells, icon) {
                    self.list_error = true;
                    break;
                }
                self.visible.push(i);
            }
        }
        unsafe {
            if SendMessageW(self.list, LVM_GETITEMCOUNT, 0, 0) != self.visible.len() as isize {
                self.list_error = true;
            }
            if self.list_error {
                self.visible.clear();
                self.selected_details = None;
                bump_list_epoch();
                SendMessageW(self.list, LVM_DELETEALLITEMS, 0, 0);
            }
            SendMessageW(self.list, WM_SETREDRAW, 1, 0);
            InvalidateRect(self.list, null(), 0);
        }
    }
    fn poll_deep(&mut self) {
        let Some(task) = self.search_task.as_ref() else {
            unsafe {
                KillTimer(self.root, SEARCH_TIMER_ID);
            }
            return;
        };
        let task_generation = task.generation();
        if !search_event_current(
            self.deep
                .as_ref()
                .and_then(|d| (!d.finished).then_some(d.generation)),
            self.search_generation,
            task_generation,
        ) {
            unsafe {
                KillTimer(self.root, SEARCH_TIMER_ID);
            }
            return;
        }
        let finished_worker = task.is_finished();
        let polled = task.poll();
        if finished_worker && polled.is_none() {
            if let Some(d) = self.deep.as_mut() {
                if d.completion.is_none() {
                    d.completion = Some("Worker ended without report (partial)".into());
                }
            }
        }
        if let Some(report) = polled {
            if !search_event_current(
                self.deep.as_ref().map(|d| d.generation),
                task_generation,
                report.generation,
            ) {
                return;
            }
            if let Some(d) = self.deep.as_mut() {
                d.progress = report.progress;
                for hit in report.hits {
                    if d.pending.len() + d.results.len() < SEARCH_UI_RESULT_CAP {
                        d.pending.push_back(hit);
                    } else {
                        d.ui_skipped = d.ui_skipped.saturating_add(1);
                    }
                }
                if let Some(summary) = report.done {
                    d.completion = Some(completion_text(&summary));
                    d.progress = summary.progress;
                } else if finished_worker && d.completion.is_none() {
                    d.completion = Some("Worker ended without report (partial)".into());
                }
            }
        }
        let batch = if let Some(d) = self.deep.as_mut() {
            let count = d.pending.len().min(SEARCH_ROWS_PER_TICK);
            d.pending.drain(..count).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        self.append_deep_batch(batch);
        let finalize = self
            .deep
            .as_ref()
            .is_some_and(|d| d.completion.is_some() && d.pending.is_empty() && !d.finished);
        if finalize {
            if let Some(d) = self.deep.as_mut() {
                d.finished = true;
                if d.ui_skipped > 0 || self.list_error {
                    let reason = d.completion.as_deref().unwrap_or("Stopped");
                    d.completion = Some(format!("{reason} (UI partial)"));
                }
                let reason = d.completion.as_deref().unwrap_or("Stopped (partial)");
                unsafe {
                    SetWindowTextW(
                        self.root,
                        w(&format!("Lite Files - Deep: {reason}")).as_ptr(),
                    );
                }
            }
            unsafe {
                KillTimer(self.root, SEARCH_TIMER_ID);
            }
            drop(self.search_task.take());
            // Keep discovery order and selected row identity at completion.
            // Only an explicit user sort may rebuild the bounded list now.
            unsafe {
                EnableWindow(self.sort_button, 1);
                EnableWindow(self.direction, 1);
            }
            self.status(self.list_error);
        } else {
            self.status(self.list_error);
        }
    }
    fn selected_row(&self) -> Option<usize> {
        let idx = unsafe {
            SendMessageW(
                self.list,
                LVM_GETNEXTITEM,
                usize::MAX,
                LVNI_SELECTED as isize,
            )
        };
        usize::try_from(idx)
            .ok()
            .filter(|i| *i < self.visible.len())
    }
    fn selected_index(&self) -> Option<usize> {
        if self.address_sync_failed {
            return None;
        }
        self.selected_row()
            .and_then(|i| self.visible.get(i))
            .copied()
            .filter(|i| *i < self.active_len())
    }
    fn capture_selected_details(&mut self) {
        self.selected_details = self.selected_index().map(|i| {
            let unavailable = SelectedDetails {
                kind: Kind::Blocked,
                bytes: None,
                modified: None,
                attributes: None,
            };
            let Ok((selected, kind)) = self.active_path(i) else {
                return (i, unavailable);
            };
            if kind == Kind::Blocked {
                return (i, unavailable);
            }
            match guard_local(&selected) {
                Ok(m) if kind == Kind::File && m.is_file() || kind == Kind::Dir && m.is_dir() => {
                    let bits = m.file_attributes();
                    (
                        i,
                        SelectedDetails {
                            kind,
                            bytes: if kind == Kind::File {
                                Some(m.len())
                            } else {
                                None
                            },
                            modified: m.modified().ok(),
                            attributes: Some(Attributes {
                                read_only: bits & FILE_ATTRIBUTE_READONLY != 0,
                                hidden: bits & FILE_ATTRIBUTE_HIDDEN != 0,
                            }),
                        },
                    )
                }
                _ => (i, unavailable),
            }
        });
        self.status(self.list_error);
    }
    fn clear_filter(&mut self) -> io::Result<()> {
        self.stop_deep(true);
        let current = read_text(self.search, 256)?;
        if current.is_empty() {
            return Ok(());
        }
        contextual(
            set_editor_text(self.search, OsStr::new(""), 256),
            "Cannot clear filter",
        )?;
        // Keep keyboard focus where the user was. Address and history are not
        // modified. Native combo popup handling exits the popup instead.
        self.refresh();
        Ok(())
    }
    fn reveal(&self) -> io::Result<()> {
        let (path, kind) = contextual(self.selected(), "Cannot show in Explorer")?;
        show_selection_in_explorer(&path, kind)?;
        self.message("Explorer selection requested (no Open action).");
        Ok(())
    }
    fn status(&self, allocation_error: bool) {
        if self.address_sync_failed {
            self.message(
                "Address sync failed. Refresh or enter a valid address to restore the listing.",
            );
            return;
        }
        if let (Some(i), Some((j, d))) = (self.selected_index(), self.selected_details) {
            if i == j {
                self.message(&selected_status(d));
                return;
            }
        }
        if let Some(d) = self.deep.as_ref() {
            let reason = if d.finished {
                d.completion.as_deref().unwrap_or("Stopped (partial)")
            } else if d.completion.is_some() {
                "Finishing"
            } else {
                "Searching"
            };
            let shown = self.visible.len();
            let skipped = d.progress.skipped.saturating_add(d.ui_skipped);
            self.message(&format!(
                "Deep: {reason} · {shown}/{} found · {} scanned · {skipped} skip ({} policy) · {} err{}",
                d.progress.matches,
                d.progress.visited,
                d.progress.policy_skipped,
                d.progress.errors,
                if allocation_error {
                    " · list unavailable"
                } else {
                    ""
                }
            ));
            return;
        }
        let n = self.visible.len();
        let bytes = size_text(bytes_in_view(&self.entries, &self.visible));
        self.message(&format!(
            "{n} / {} entries · {bytes}{}{}{}",
            self.entries.len(),
            if self.capped {
                " · first 4096 only"
            } else {
                ""
            },
            if self.skipped > 0 {
                " · unavailable entries"
            } else {
                ""
            },
            if allocation_error {
                " · list unavailable"
            } else if read_text(self.search, 256).is_ok_and(|q| !q.is_empty()) {
                " · Enter: Deep Search"
            } else {
                ""
            }
        ));
    }
    fn refresh(&mut self) {
        if self.address_sync_failed {
            self.visible.clear();
            self.selected_details = None;
            self.status(true);
            return;
        }
        let filtered = if let Some(d) = self.deep.as_ref() {
            (0..d.results.len()).collect::<Vec<_>>()
        } else {
            let q = read_text(self.search, 256).unwrap_or_default();
            matches(&self.entries, &q.to_string_lossy())
        };
        bump_list_epoch();
        self.selected_details = None;
        self.visible.clear();
        let mut allocation_error = false;
        unsafe {
            SendMessageW(self.list, WM_SETREDRAW, 0, 0);
            SendMessageW(self.list, LVM_DELETEALLITEMS, 0, 0);
            if SendMessageW(self.list, LVM_GETITEMCOUNT, 0, 0) != 0 {
                allocation_error = true;
            }
        }
        if !allocation_error {
            for i in filtered {
                let row = self.visible.len();
                let Some((cells, icon)) = self.display_cells(i) else {
                    allocation_error = true;
                    break;
                };
                if !append_report_row(self.list, row, cells, icon) {
                    allocation_error = true;
                    break;
                }
                self.visible.push(i);
            }
        }
        unsafe {
            if SendMessageW(self.list, LVM_GETITEMCOUNT, 0, 0) != self.visible.len() as isize {
                allocation_error = true;
            }
            if allocation_error {
                // The native control may still contain old/partial rows. An
                // empty mapping fails closed even if deletion also fails.
                self.visible.clear();
                SendMessageW(self.list, LVM_DELETEALLITEMS, 0, 0);
            }
            SendMessageW(self.list, WM_SETREDRAW, 1, 0);
            InvalidateRect(self.list, null(), 1);
        }
        self.list_error = allocation_error;
        self.status(allocation_error);
    }

    // Commit address/filter + model/history as one transaction. A failed
    // setter must never leave a new cwd paired with the old edit or list.
    fn sync_navigation_editors(&mut self, next: &Path) -> io::Result<()> {
        let previous = self.cwd.as_os_str().to_owned();
        let previous_filter = read_text(self.search, 256)?;
        let _guard = ProgrammaticEdit::begin();
        let change: io::Result<()> = (|| {
            set_editor_text(self.path, next.as_os_str(), MAX_PATH_CHARS)?;
            set_editor_text(self.search, OsStr::new(""), 256)?;
            reset_address_caret(self.path);
            Ok(())
        })();
        if let Err(e) = change {
            let address_ok = set_editor_text(self.path, &previous, MAX_PATH_CHARS).is_ok();
            let filter_ok = set_editor_text(self.search, &previous_filter, 256).is_ok();
            if address_ok {
                reset_address_caret(self.path);
            }
            if !address_ok || !filter_ok {
                // Old native rows (if any remain) cannot be activated through
                // an empty model mapping. Recovery is an explicit Refresh or
                // a new successfully validated address.
                bump_list_epoch();
                self.visible.clear();
                self.selected_details = None;
                self.list_error = true;
                self.address_sync_failed = true;
                unsafe {
                    SendMessageW(self.list, LVM_DELETEALLITEMS, 0, 0);
                }
            }
            return Err(io::Error::other(format!(
                "Address update failed; folder not changed: {e}"
            )));
        }
        Ok(())
    }
    fn verify_startup_address(&self) -> io::Result<()> {
        if self.cwd.as_os_str().is_empty()
            || read_text(self.path, MAX_PATH_CHARS)?.as_os_str() != self.cwd.as_os_str()
        {
            return Err(err(
                "Startup address could not be displayed exactly; no blank folder view was opened.",
            ));
        }
        reset_address_caret(self.path);
        Ok(())
    }
    fn update_dir(&mut self, next: PathBuf, travel: Option<Travel>) -> io::Result<()> {
        self.stop_deep(true);
        // Until read succeeds, neither current folder nor history is changed.
        let (mut entries, capped, skipped) = contextual(
            list_dir(&next),
            "Cannot open folder (current folder unchanged)",
        )?;
        order(&mut entries, self.sort);
        self.sync_navigation_editors(&next)?;
        self.address_sync_failed = false;
        if let Some(d) = travel {
            self.history.commit(d, self.cwd.clone());
        } else {
            self.history.visit(&self.cwd, &next);
        }
        self.cwd = next;
        self.entries = entries;
        self.capped = capped;
        self.skipped = skipped;
        self.set_history_buttons();
        self.sync_drive();
        self.refresh();
        Ok(())
    }
    fn enter(&mut self, next: PathBuf) -> io::Result<()> {
        self.update_dir(next, None)
    }
    fn travel(&mut self, d: Travel) -> io::Result<()> {
        self.stop_deep(true);
        if let Some(p) = self.history.peek(d) {
            self.update_dir(p.to_owned(), Some(d))?;
        }
        Ok(())
    }
    fn go_address(&mut self) -> io::Result<()> {
        if !ui_ready() {
            return Ok(());
        }
        self.stop_deep(true);
        let raw = contextual(read_text(self.path, MAX_PATH_CHARS), "Cannot read address")?;
        match go_address_intent(ui_ready(), &raw) {
            GoAddress::IgnoreBeforeReady => return Ok(()),
            GoAddress::RestoreCurrent => {
                if let Err(e) = contextual(
                    set_editor_text(self.path, self.cwd.as_os_str(), MAX_PATH_CHARS),
                    "Cannot restore current address",
                ) {
                    self.address_sync_failed = true;
                    self.refresh();
                    return Err(e);
                }
                reset_address_caret(self.path);
                self.message(if self.address_sync_failed {
                    "Address restored. Refresh to recover the listing."
                } else {
                    "Address was empty; current folder unchanged."
                });
                return Ok(());
            }
            GoAddress::Navigate => {}
        }
        let next = contextual(
            resolve_path(&self.cwd, PathBuf::from(raw)),
            "Invalid directory address",
        )?;
        self.enter(next)?;
        unsafe {
            SetFocus(self.list);
        }
        Ok(())
    }
    fn select_drive(&mut self) -> io::Result<()> {
        self.stop_deep(true);
        let i = unsafe { SendMessageW(self.drive, CB_GETCURSEL, 0, 0) };
        if let Some(d) = usize::try_from(i).ok().and_then(|i| self.drives.get(i)) {
            if let Err(e) = self.enter(d.clone()) {
                self.sync_drive();
                return Err(e);
            }
        }
        Ok(())
    }
    fn resort(&mut self) {
        if self.search_running() {
            self.message("Deep Search is streaming. Sort after it finishes.");
            return;
        }
        let sort = self.sort;
        if let Some(d) = self.deep.as_mut() {
            d.explicitly_sorted = true;
            d.results.sort_unstable_by(|a, b| {
                compare_entries(&a.entry, &b.entry, sort).then_with(|| a.relative.cmp(&b.relative))
            });
        }
        // The sort preference is shared with the one-level view. Keep its
        // preserved entries ordered on this explicit user action, so leaving
        // Deep Search never displays a new arrow over stale shallow ordering.
        order(&mut self.entries, sort);

        visual::set_sort(self.sort);
        unsafe {
            SetWindowTextW(self.direction, w(direction_text(self.sort)).as_ptr());
        }
        self.refresh();
    }
    fn selected_entry(&self) -> io::Result<&Entry> {
        let item = self
            .selected_index()
            .ok_or_else(|| err("Select an entry first."))?;
        self.active_entry(item)
            .ok_or_else(|| err("Selection is no longer available."))
    }
    fn selected(&self) -> io::Result<(PathBuf, Kind)> {
        let item = self
            .selected_index()
            .ok_or_else(|| err("Select an entry first."))?;
        self.active_path(item)
    }
    fn guard_deep_copy(&self, p: &Path, kind: Kind) -> io::Result<()> {
        if self.deep.is_none() {
            return Ok(());
        }
        let md = contextual(guard_local(p), "Cannot copy search result")?;
        if kind == Kind::File && md.is_file() || kind == Kind::Dir && md.is_dir() {
            Ok(())
        } else {
            Err(err("Search result changed; repeat the search."))
        }
    }
    fn activate(&mut self) -> io::Result<()> {
        let (p, k) = contextual(self.selected(), "Cannot open entry")?;
        if k == Kind::Blocked {
            return Err(err(
                "This entry is blocked. Copy path/name is available; no file opened.",
            ));
        }
        let md = contextual(guard_local(&p), "Cannot open selected entry")?;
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
        self.stop_deep(true);
        if let Some(p) = self.cwd.parent() {
            self.enter(p.to_owned())?;
        }
        Ok(())
    }
    fn copy(&self) -> io::Result<()> {
        let (path, kind) = self.selected()?;
        self.guard_deep_copy(&path, kind)?;
        contextual(copy_text(self.root, path.as_os_str()), "Cannot copy path")?;
        self.message("Path copied to clipboard.");
        Ok(())
    }
    fn copy_name(&self) -> io::Result<()> {
        if self.deep.is_some() {
            let (path, kind) = self.selected()?;
            self.guard_deep_copy(&path, kind)?;
            let name = path
                .file_name()
                .ok_or_else(|| err("Search result has no filename."))?;
            contextual(copy_text(self.root, name), "Cannot copy name")?;
        } else {
            contextual(
                copy_text(self.root, &self.selected_entry()?.name),
                "Cannot copy name",
            )?;
        }
        self.message("Name copied to clipboard.");
        Ok(())
    }
    fn focus_kind(&self, h: HWND) -> (Focus, HWND) {
        if h == self.root {
            return (Focus::Root, h);
        }
        if h == self.list {
            return (Focus::List, h);
        }
        if h == self.path {
            return (Focus::Address, h);
        }
        if h == self.search {
            return (Focus::Filter, h);
        }
        {
            let combo = self.drive;
            let mut info: COMBOBOXINFO = unsafe { std::mem::zeroed() };
            info.cbSize = std::mem::size_of_val(&info) as u32;
            let own = h == combo
                || unsafe { IsChild(combo, h) } != 0
                || (unsafe { GetComboBoxInfo(combo, &mut info) } != 0
                    && (!info.hwndList.is_null()
                        && (info.hwndList == h || unsafe { IsChild(info.hwndList, h) } != 0)));
            if own {
                let popup = unsafe { SendMessageW(combo, CB_GETDROPPEDSTATE, 0, 0) } != 0;
                return (
                    if popup {
                        Focus::ComboPopup
                    } else {
                        Focus::Combo
                    },
                    combo,
                );
            }
        }
        if [
            self.back,
            self.forward,
            self.up,
            self.go,
            self.open,
            self.copy,
            self.show_explorer,
            self.sort_button,
            self.direction,
            self.refresh_button,
            self.favorites_button,
        ]
        .contains(&h)
        {
            return (Focus::Button, h);
        }
        (Focus::Other, h)
    }
    fn tab_from(&self, h: HWND, reverse: bool) {
        let group = [
            self.back,
            self.forward,
            self.up,
            self.drive,
            self.path,
            self.go,
            self.search,
            self.open,
            self.show_explorer,
            self.copy,
            self.sort_button,
            self.direction,
            self.refresh_button,
            self.favorites_button,
            self.list,
        ];
        let mut i =
            group
                .iter()
                .position(|x| *x == h)
                .unwrap_or(if reverse { 0 } else { group.len() - 1 });
        let step = if reverse { group.len() - 1 } else { 1 };
        for _ in 0..group.len() {
            i = (i + step) % group.len();
            if unsafe { IsWindowEnabled(group[i]) } != 0
                && unsafe { IsWindowVisible(group[i]) } != 0
            {
                unsafe {
                    SetFocus(group[i]);
                }
                break;
            }
        }
    }
    fn keyboard(&mut self, m: &MSG) -> Option<io::Result<()>> {
        if self.small {
            return None;
        }
        let key = match m.wParam as u16 {
            VK_LEFT => Key::Left,
            VK_RIGHT => Key::Right,
            VK_UP => Key::Up,
            VK_TAB => Key::Tab,
            VK_RETURN => Key::Enter,
            VK_BACK => Key::Backspace,
            VK_ESCAPE => Key::Escape,
            0x43 => Key::C,
            0x44 => Key::D,
            0x46 => Key::F,
            0x4c => Key::L,
            VK_F5 => Key::F5,
            _ => Key::Other,
        };
        // SYSKEYDOWN carries Alt state at the time the message was generated.
        // Use the target HWND, including a combo's internal child/popup, not
        // an arbitrary foreground window. AltGr (Ctrl+Alt) remains text input.
        let modifiers = Modifiers {
            control: unsafe { GetKeyState(VK_CONTROL as i32) } < 0,
            alt: (m.message == WM_SYSKEYDOWN && m.lParam & (1isize << 29) != 0)
                || unsafe { GetKeyState(VK_MENU as i32) } < 0,
            shift: unsafe { GetKeyState(VK_SHIFT as i32) } < 0,
        };
        let (focus, owner) = self.focus_kind(m.hwnd);
        if self.deep.is_some()
            && focus == Focus::ComboPopup
            && key == Key::Escape
            && !modifiers.alt
            && !modifiers.control
        {
            self.stop_deep(true);
            return None; // Native dropdown still receives Esc/cancel.
        }
        let action = shortcut(focus, key, modifiers)?;
        // Held keys must not repeatedly open files or traverse a long history.
        let repeated = m.lParam & (1isize << 30) != 0;
        if repeated
            && !matches!(
                action,
                Shortcut::Tab(_) | Shortcut::FocusAddress | Shortcut::FocusFilter
            )
        {
            return Some(Ok(()));
        }
        let result = match action {
            Shortcut::Travel(d) => self.travel(d),
            Shortcut::Parent => self.up(),
            Shortcut::Tab(reverse) => {
                self.tab_from(owner, reverse);
                Ok(())
            }
            Shortcut::FocusAddress => {
                unsafe {
                    SetFocus(self.path);
                    SendMessageW(self.path, EM_SETSEL, 0, -1);
                }
                Ok(())
            }
            Shortcut::FocusFilter => {
                unsafe {
                    SetFocus(self.search);
                }
                Ok(())
            }
            Shortcut::DeepSearch => self.start_deep(),
            Shortcut::Activate => self.activate(),
            Shortcut::GoAddress => self.go_address(),
            Shortcut::CopyPath => self.copy(),
            Shortcut::CopyName => self.copy_name(),
            Shortcut::ClearFilter => self.clear_filter(),
            Shortcut::Refresh => self.reload(),
            Shortcut::ClickButton => {
                unsafe {
                    if IsWindowEnabled(owner) != 0 {
                        SendMessageW(owner, BM_CLICK, 0, 0);
                    }
                }
                Ok(())
            }
        };
        Some(result)
    }
    fn command(&mut self, wp: usize, lp: isize) -> io::Result<()> {
        if !ui_ready() {
            return Ok(());
        }
        let id = wp & 0xffff;
        let n = (wp >> 16) & 0xffff;
        let h = lp as HWND;
        match id {
            BACK if h == self.back && n == 0 => self.travel(Travel::Back),
            FORWARD if h == self.forward && n == 0 => self.travel(Travel::Forward),
            GO if h == self.go && n == 0 => self.go_address(),
            DRIVE
                if h == self.drive
                    && (n == CBN_SETFOCUS as usize || n == CBN_KILLFOCUS as usize) =>
            {
                visual::invalidate_frames(self.root);
                Ok(())
            }
            ADDRESS | SEARCH
                if (h == self.path || h == self.search)
                    && (n == EN_SETFOCUS as usize || n == EN_KILLFOCUS as usize) =>
            {
                visual::invalidate_frames(self.root);
                Ok(())
            }
            DRIVE if h == self.drive && n == CBN_SELENDOK as usize => self.select_drive(),
            SORT if h == self.sort_button && n == 0 => self.sort_menu(),
            DIRECTION if h == self.direction && n == 0 => {
                if self.search_running() {
                    return Err(err("Deep Search is streaming. Sort after it finishes."));
                }
                self.sort.descending = !self.discovery_order() && !self.sort.descending;
                self.resort();
                Ok(())
            }
            UP if h == self.up && n == 0 => self.up(),
            OPEN if h == self.open && n == 0 => self.activate(),
            COPY if h == self.copy && n == 0 => self.copy_menu(),
            SHOW_EXPLORER if h == self.show_explorer && n == 0 => self.reveal(),
            REFRESH_BUTTON if h == self.refresh_button && n == 0 => self.reload(),
            PINS if h == self.favorites_button && n == 0 => self.favorites_menu(),
            SEARCH if h == self.search && n == EN_CHANGE as usize => {
                if self.deep.is_some() {
                    self.stop_deep(true);
                } else {
                    self.refresh();
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}
pub fn run(
    start: Option<PathBuf>,
    favorites: Option<PathBuf>,
    theme: FmTheme,
    glass: bool,
) -> io::Result<()> {
    let class = w(CLASS);
    let mname = w("Local\\LiteShell.Files.v01.Instance");
    // Keep the handle alive for the whole UI lifetime, even when other clients exit.
    let handle = unsafe { CreateMutexW(null(), 0, mname.as_ptr()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let dupe = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _mutex = Mutex(handle);
    // The mutex is a session identity only. Never activate an arbitrary class
    // window and never report a new launch success for a duplicate process.
    ensure_new_instance(dupe)?;
    let saved = match favorites {
        Some(p) => read_favorites(p)?,
        None => Vec::new(),
    };
    let first = match start {
        Some(p) => {
            if directory_form(p.as_os_str()).map_err(|s| err(&s))? == DirectoryForm::DriveAbsolute {
                resolve_path(Path::new(""), p)?
            } else {
                resolve_path(&env::current_dir()?, p)?
            }
        }
        None => [
            env::var_os("USERPROFILE").map(PathBuf::from),
            env::current_dir().ok(),
            Some(PathBuf::from("C:\\")),
        ]
        .into_iter()
        .flatten()
        .chain(local_drives())
        .find(|p| guard_local(p).is_ok_and(|m| m.is_dir()))
        .ok_or_else(|| err("No accessible local initial directory."))?,
    };
    if !contextual(
        guard_local(&first),
        "Cannot open requested startup directory",
    )?
    .is_dir()
    {
        return Err(err("The requested startup address is not a directory."));
    }
    UI_READY.with(|f| f.set(false));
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
    let classes = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LISTVIEW_CLASSES,
    };
    if unsafe { InitCommonControlsEx(&classes) } == 0 {
        return Err(err("Cannot initialize native ListView controls."));
    }
    let _skin = visual::SkinGuard::install(theme)?;
    // Resource icons loaded with LoadIconW/LR_SHARED are shared handles:
    // Windows owns them. Do not call DestroyIcon on these handles.
    let mut icon = unsafe { LoadIconW(instance, APP_ICON_ID as *const u16) };
    if icon.is_null() {
        icon = unsafe { LoadIconW(null_mut(), IDI_APPLICATION) };
    }
    let mut small_icon = unsafe {
        LoadImageW(
            instance,
            APP_ICON_ID as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        )
    } as HICON;
    if small_icon.is_null() {
        small_icon = icon;
    }
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(proc),
        hInstance: instance,
        hIcon: icon,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: null_mut(),
        lpszClassName: class.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { RegisterClassW(&wc) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let dpi = unsafe { GetDpiForSystem() }.clamp(96, 384) as i32;
    let root = unsafe {
        CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.as_ptr(),
            w("Lite Files").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            920 * dpi / 96,
            560 * dpi / 96,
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
    unsafe {
        if !icon.is_null() {
            SendMessageW(root, WM_SETICON, ICON_BIG as usize, icon as isize);
        }
        if !small_icon.is_null() {
            SendMessageW(root, WM_SETICON, ICON_SMALL as usize, small_icon as isize);
        }
    }
    let _glass = shell_platform::configure_glass(
        root as isize,
        glass,
        theme == FmTheme::Dark,
        shell_platform::GlassKind::Files,
    );
    let list = child(
        root,
        "SysListView32",
        "",
        LIST,
        WS_TABSTOP | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | LVS_SHAREIMAGELISTS,
        0,
        instance,
    )?;
    let header = init_report(list)?;
    let mut ui = Ui {
        root,
        back: child(root, "BUTTON", "←", BACK, WS_TABSTOP, 0, instance)?,
        forward: child(root, "BUTTON", "→", FORWARD, WS_TABSTOP, 0, instance)?,
        drive: child(
            root,
            "COMBOBOX",
            "",
            DRIVE,
            WS_TABSTOP
                | WS_VSCROLL
                | CBS_DROPDOWNLIST as u32
                | CBS_OWNERDRAWFIXED as u32
                | CBS_HASSTRINGS as u32,
            0,
            instance,
        )?,
        go: child(root, "BUTTON", "Go", GO, WS_TABSTOP, 0, instance)?,
        sort_button: child(root, "BUTTON", "Sort", SORT, WS_TABSTOP, 0, instance)?,
        refresh_button: child(
            root,
            "BUTTON",
            "Refresh",
            REFRESH_BUTTON,
            WS_TABSTOP,
            0,
            instance,
        )?,
        direction: child(
            root,
            "BUTTON",
            direction_text(Sort::default()),
            DIRECTION,
            WS_TABSTOP,
            0,
            instance,
        )?,
        header,
        drives: Vec::new(),
        history: History::default(),
        sort: Sort::default(),
        up: child(root, "BUTTON", "↑", UP, WS_TABSTOP, 0, instance)?,
        open: child(root, "BUTTON", "Open", OPEN, WS_TABSTOP, 0, instance)?,
        copy: child(root, "BUTTON", "Copy", COPY, WS_TABSTOP, 0, instance)?,
        show_explorer: child(
            root,
            "BUTTON",
            "Show in Explorer",
            SHOW_EXPLORER,
            WS_TABSTOP,
            0,
            instance,
        )?,
        selected_details: None,
        favorites_button: child(root, "BUTTON", "Favorites", PINS, WS_TABSTOP, 0, instance)?,
        pins: Pins::default(),
        saved,
        search: child(
            root,
            "EDIT",
            "",
            SEARCH,
            WS_TABSTOP | ES_AUTOHSCROLL as u32,
            0,
            instance,
        )?,
        list,
        path: child(
            root,
            "EDIT",
            "",
            ADDRESS,
            WS_TABSTOP | ES_AUTOHSCROLL as u32,
            0,
            instance,
        )?,
        status: child(root, "STATIC", "", 107, 0x4080, 0, instance)?,
        cwd: PathBuf::new(),
        entries: Vec::new(),
        visible: Vec::new(),
        capped: false,
        skipped: 0,
        font: null_mut(),
        font_dpi: 0,
        images: None,
        images_dpi: 0,
        small: false,
        list_error: false,
        address_sync_failed: false,
        deep: None,
        search_task: None,
        search_generation: 0,
    };
    unsafe {
        SendMessageW(ui.path, EM_SETLIMITTEXT, MAX_PATH_CHARS, 0);
        SendMessageW(ui.search, EM_SETLIMITTEXT, 256, 0);
        SendMessageW(
            ui.search,
            EM_SETCUEBANNER,
            0,
            w("Filter... Enter: Deep").as_ptr() as isize,
        );
    }
    // Size the Unicode editors before setting startup text. No queued
    // child notifications can navigate until this transaction is verified.
    ui.layout();
    ui.reload_drives()?;
    ui.enter(first)?;
    ui.verify_startup_address()?;
    unsafe {
        ShowWindow(root, SW_SHOWNORMAL);
    }
    ui.layout();
    ui.verify_startup_address()?;
    unsafe {
        SetFocus(ui.list);
    }
    UI_READY.with(|f| f.set(true));
    loop {
        let mut m: MSG = unsafe { std::mem::zeroed() };
        let result = unsafe { GetMessageW(&mut m, null_mut(), 0, 0) };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        if result == 0 {
            return Ok(());
        }
        if m.hwnd == root && m.message == WM_TIMER && m.wParam == SEARCH_TIMER_ID {
            ui.poll_deep();
            continue;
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
        if m.hwnd == root && m.message == LIST_SELECTION {
            if m.wParam == list_epoch() {
                ui.capture_selected_details();
            }
            continue;
        }
        if m.hwnd == root && m.message == LIST_ACTIVATE {
            if m.lParam as usize == list_epoch() && ui.selected_row() == Some(m.wParam) {
                if let Err(e) = ui.activate() {
                    ui.message(&e.to_string());
                }
            }
            continue;
        }
        if m.hwnd == root && m.message == LIST_COLUMN {
            if m.lParam as usize == list_epoch() {
                if ui.search_running() {
                    ui.message("Deep Search is streaming. Sort after it finishes.");
                } else if let Some(mut sort) = sort_from_column(ui.sort, m.wParam as i32) {
                    if ui.discovery_order() {
                        sort.descending = false;
                    }
                    ui.sort = sort;
                    ui.resort();
                }
            }
            continue;
        }
        if m.message == WM_KEYDOWN || m.message == WM_SYSKEYDOWN {
            if let Some(result) = ui.keyboard(&m) {
                if let Err(e) = result {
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
