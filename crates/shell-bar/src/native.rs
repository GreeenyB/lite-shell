//! Window ownership stays in the message loop. The WndProc never mutates the
//! application model, so synchronous reentry by USER32 cannot alias it.
use super::{
    layout::{place, Item, Slots},
    BarModule,
};
use shell_core::{Action, Context, Event, Module, Theme, WindowInfo};
use shell_platform::{AppBar, Instance, Replacement};
use std::{
    cell::{Cell, RefCell},
    io,
    mem::zeroed,
    panic::{catch_unwind, AssertUnwindSafe},
    process::{Command, Stdio},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetLocalTime},
    UI::{
        HiDpi::{
            GetDpiForWindow, SetProcessDpiAwarenessContext,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        },
        WindowsAndMessaging::*,
    },
};

use shell_platform::{WindowEvents, WINDOWS_CHANGED as CHANGE};
const CLICK: u32 = WM_APP + 52;
const REPOSITION: u32 = WM_APP + 53;
const CALLBACK: u32 = WM_APP + 54;
const STOP: u32 = WM_APP + 55;
const REFRESH: usize = 0x432;
const HEALTH: usize = 0x431;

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
}
fn colors(t: Theme) -> Colors {
    match t {
        Theme::Dark => Colors {
            bg: 0x29241e,
            text: 0xf4f2ec,
            muted: 0xbfbbb0,
            focus: 0x79582c,
        },
        Theme::Light => Colors {
            bg: 0xf5f4ef,
            text: 0x211d14,
            muted: 0x514d40,
            focus: 0xe2cda5,
        },
    }
}
struct Frame {
    slots: Slots,
    labels: Vec<String>,
    clock: String,
    active: Option<usize>,
    palette: Colors,
    pages: usize,
    height: i32,
}
thread_local! {static FRAME:RefCell<Option<Frame>>=const {RefCell::new(None)};static FONT:Cell<isize>=const {Cell::new(0)};}

unsafe fn paint(hwnd: HWND) {
    // The paint DC always comes from this window, and is released even if formatting panics.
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
    let _ps = Painting(hwnd, ps);
    if dc.is_null() {
        return;
    }
    FRAME.with(|c| {
        let b = c.borrow();
        let Some(f) = b.as_ref() else {
            return;
        };
        let brush = GetStockObject(DC_BRUSH) as HBRUSH;
        let font = FONT.get();
        let font = if font == 0 {
            GetStockObject(DEFAULT_GUI_FONT)
        } else {
            font as HGDIOBJ
        };
        let prev = SelectObject(dc, font);
        let bg = SetBkMode(dc, TRANSPARENT as i32);
        let mut client = zeroed();
        GetClientRect(hwnd, &mut client);
        SetDCBrushColor(dc, f.palette.bg);
        FillRect(dc, &client, brush);
        for &(l, r, item) in &f.slots {
            let mut rect = RECT {
                left: l,
                top: 0,
                right: r,
                bottom: f.height,
            };
            let active = matches!(item,Item::Window(i) if Some(i)==f.active);
            if active {
                SetDCBrushColor(dc, f.palette.focus);
                FillRect(dc, &rect, brush);
            }
            SetTextColor(
                dc,
                if matches!(item, Item::Clock) {
                    f.palette.muted
                } else {
                    f.palette.text
                },
            );
            let s = match item {
                Item::Files => "Files",
                Item::Window(i) => f.labels.get(i).map(String::as_str).unwrap_or(""),
                Item::Next => ">",
                Item::Clock => &f.clock,
                Item::Close => "Exit",
            };
            let txt = wide(s);
            let align = if matches!(item, Item::Window(_)) {
                rect.left += 5;
                rect.right -= 2;
                DT_LEFT
            } else {
                DT_CENTER
            };
            if rect.right > rect.left {
                DrawTextW(
                    dc,
                    txt.as_ptr(),
                    (txt.len() - 1) as i32,
                    &mut rect,
                    align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
            }
        }
        if !prev.is_null() {
            SelectObject(dc, prev);
        }
        SetBkMode(dc, bg);
    });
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
            PostMessageW(h, CLICK, 0, l);
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            PostMessageW(h, REPOSITION, 0, 0);
            0
        }
        CALLBACK if w == 1 => {
            PostMessageW(h, REPOSITION, 0, 0);
            0
        } // ABN_POSCHANGED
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
    fn set(&self, dpi: u32) {
        unsafe {
            let height = -(14 * dpi.clamp(48, 768) as i32 / 96);
            let f = CreateFontW(
                height,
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
                CLEARTYPE_QUALITY as u32,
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

fn now() -> String {
    unsafe {
        let mut t = zeroed();
        GetLocalTime(&mut t);
        format!("{:02}:{:02}", t.wHour, t.wMinute)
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
fn scaled(d: u32) -> i32 {
    32 * d.clamp(48, 768) as i32 / 96
}
fn refresh_windows(c: &mut Context) {
    c.state.windows = shell_platform::windows()
        .into_iter()
        .map(|w| WindowInfo {
            id: w.id,
            title: w.title,
        })
        .collect();
}
fn frame(h: HWND, c: &Context, m: &BarModule, page: &mut usize, palette: Colors) {
    let (w, height) = dims(h);
    let (slots, pages) = place(
        w,
        dpi(h),
        c.state.files_enabled,
        c.state.windows.len(),
        *page,
    );
    *page = (*page).min(pages - 1);
    let foreground = unsafe { GetForegroundWindow() } as isize;
    let active = c.state.windows.iter().position(|w| w.id == foreground);
    FRAME.set(Some(Frame {
        slots,
        labels: m.render(&c.state).labels,
        clock: c.state.clock.clone(),
        active,
        palette,
        pages,
        height,
    }));
    unsafe {
        InvalidateRect(h, null(), 0);
    }
}
fn files() -> io::Result<()> {
    let existing = unsafe { FindWindowW(wide("LiteShell.Files.v01").as_ptr(), null()) };
    if !existing.is_null() {
        return shell_platform::toggle(existing as isize);
    }
    // Absolute sibling, never PATH lookup, no invoked shell, no user-controlled command.
    let exe = std::env::current_exe()?;
    let fm = exe
        .parent()
        .ok_or_else(|| fail("No executable directory"))?
        .join("lite-fm.exe");
    Command::new(fm)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

fn floating(h: HWND) {
    unsafe {
        SetWindowPos(
            h,
            HWND_TOPMOST,
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN),
            scaled(dpi(h)),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

pub fn run(
    files_enabled: bool,
    replace: bool,
    instance: &Instance,
    theme: Theme,
    hide_secondary: bool,
) -> io::Result<()> {
    let mut m = BarModule;
    let mut c = Context::default();
    c.state.files_enabled = files_enabled;
    c.state.clock = now();
    m.init(&mut c)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let result = unsafe {
        // ERROR_ACCESS_DENIED means a manifest/host already selected a DPI context.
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
            32,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _window = OwnedWindow(h);
        let font = Font;
        font.set(dpi(h));
        let hooks = WindowEvents::install(h as isize)?;
        let palette = colors(theme);
        let mut page = 0;
        refresh_windows(&mut c);
        floating(h);
        frame(h, &c, &m, &mut page, palette);
        if SetTimer(h, HEALTH, 1000, None) == 0 {
            return Err(io::Error::last_os_error());
        }
        // A watchdog must already be armed before work-area reservation. Drop order:
        // AppBar, watchdog (restores taskbars), hooks, window, class.
        let guard = if replace {
            Some(Replacement::arm(hide_secondary)?)
        } else {
            None
        };
        let mut height = scaled(dpi(h));
        let mut ab = None;
        let mut notice: Option<std::time::Instant> = None;
        let result = (|| -> io::Result<()> {
            if replace {
                ab = Some(AppBar::register_top(h as isize, height, CALLBACK)?);
            }
            let mut msg = zeroed();
            loop {
                let result = GetMessageW(&mut msg, null_mut(), 0, 0);
                if result == -1 {
                    return Err(io::Error::last_os_error());
                }
                if result == 0 {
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
                            refresh_windows(&mut c);
                            frame(h, &c, &m, &mut page, palette);
                            continue;
                        }
                        WM_TIMER if msg.wParam == HEALTH => {
                            if instance.stop_requested() {
                                break;
                            }
                            if guard.as_ref().is_some_and(|g| !g.healthy()) {
                                return Err(fail("watchdog stopped; closing replacement"));
                            }
                            let t = if notice.is_some_and(|until| std::time::Instant::now() < until)
                            {
                                "Files err".to_string()
                            } else {
                                notice = None;
                                now()
                            };
                            if c.state.clock != t {
                                c.state.clock = t;
                                frame(h, &c, &m, &mut page, palette);
                            }
                            m.on_event(&Event::Tick, &mut c)
                                .map_err(|e| io::Error::other(format!("{e:?}")))?;
                            continue;
                        }
                        REPOSITION => {
                            let d = dpi(h);
                            let new_h = scaled(d);
                            if height != new_h {
                                height = new_h;
                                font.set(d);
                                if replace {
                                    drop(ab.take());
                                    ab = Some(AppBar::register_top(h as isize, height, CALLBACK)?);
                                }
                            }
                            if let Some(a) = ab.as_ref() {
                                a.reposition()?;
                            } else {
                                floating(h);
                            }
                            frame(h, &c, &m, &mut page, palette);
                            continue;
                        }
                        CLICK => {
                            let x = (msg.lParam as u16) as i16 as i32;
                            let (item, pages) = FRAME.with(|f| {
                                f.borrow()
                                    .as_ref()
                                    .map(|f| {
                                        (
                                            f.slots
                                                .iter()
                                                .find(|(a, b, _)| x >= *a && x < *b)
                                                .map(|v| v.2),
                                            f.pages,
                                        )
                                    })
                                    .unwrap_or((None, 1))
                            });
                            let index = match item {
                                Some(Item::Files) => Some(0),
                                Some(Item::Close) => Some(1),
                                Some(Item::Window(i)) => Some(i + 2),
                                Some(Item::Next) => {
                                    page = (page + 1) % pages;
                                    frame(h, &c, &m, &mut page, palette);
                                    None
                                }
                                _ => None,
                            };
                            if let Some(i) = index {
                                m.on_event(&Event::Click(i), &mut c)
                                    .map_err(|e| io::Error::other(format!("{e:?}")))?;
                            }
                            let mut stop = false;
                            while let Some(a) = c.bus.pop() {
                                match a {
                                    Action::Quit => stop = true,
                                    Action::OpenFiles => {
                                        if let Err(e) = files() {
                                            eprintln!("Files could not open: {e}");
                                            notice = Some(
                                                std::time::Instant::now()
                                                    + std::time::Duration::from_secs(5),
                                            );
                                            c.state.clock = "Files err".into();
                                            frame(h, &c, &m, &mut page, palette);
                                        }
                                    }
                                    Action::ToggleWindow(i) => {
                                        if let Err(e) = shell_platform::toggle(i) {
                                            eprintln!("window switch: {e}");
                                        }
                                    }
                                }
                            }
                            if stop {
                                break;
                            }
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
        // Remove our work area reservation before showing native taskbars. This
        // happens even after a recoverable message-loop or registration error.
        drop(ab.take());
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
    m.shutdown(&mut c);
    result
}
