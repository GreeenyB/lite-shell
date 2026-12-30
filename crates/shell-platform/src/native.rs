//! Boundary for the unsafe Windows calls in this crate.
//! - Kernel owns exactly one CloseHandle responsibility; HWNDs from enumeration
//!   are borrowed, untrusted and may vanish. Re-check class/PID and the system
//!   Explorer image immediately before each show/hide; do not close those HWNDs.
//! - Local UTF-16 strings are terminated and live through each synchronous API
//!   call. Fixed buffers use length in UTF-16 code units, not bytes.
//! - EnumWindows borrows a vector only for the synchronous callback; no pointer
//!   is stored by the OS. Console handlers only update an atomic flag.
//! - The process-monitor HANDLE is opened with query + synchronize rights,
//!   never with write/terminate/VM rights. The GUARD protocol allows no HWNDs
//!   from the command line. Do not replace the parent handle with PID polling.
//! - Only the authenticated recovery transaction may set the transient
//!   primary work area. No AppBar, persistent profile flag or registry write.
use crate::edges::owner_matches;
use crate::policy::{allows_class, handshake_tag, parse_handshake, valid_ready};
use crate::topology::{canonical, Monitor, MAX_MONITORS};
use std::{
    ffi::{c_void, OsString},
    io::{self, Read, Write},
    mem::{size_of, zeroed},
    os::windows::{ffi::OsStringExt, io::AsRawHandle, process::CommandExt},
    process::{Child, ChildStdin, Command, Stdio},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    Storage::FileSystem::{GetDriveTypeW, GetFileType},
    System::{
        Console::*, Pipes::PeekNamedPipe, SystemInformation::GetWindowsDirectoryW, Threading::*,
    },
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn problem(msg: &str) -> io::Error {
    io::Error::other(msg)
}
fn win(b: BOOL) -> io::Result<()> {
    if b == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
struct Kernel(HANDLE);
impl Kernel {
    fn new(h: HANDLE) -> io::Result<Self> {
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(h))
        }
    }
}
impl Drop for Kernel {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
// All handles are per interactive session, never inherited, and closed by RAII.
const SINGLE: &str = "Local\\LiteShell.01.Instance";
const STOP: &str = "Local\\LiteShell.01.Stop";
const ACK: &str = "Local\\LiteShell.01.GuardRestored";
const SYNC: u32 = 0x00100000;
static CTRL: AtomicBool = AtomicBool::new(false);
pub struct Instance {
    _mutex: Kernel,
    stop: Kernel,
}
impl Instance {
    pub fn acquire() -> io::Result<Self> {
        unsafe {
            let name = wide(SINGLE);
            // Do not drop a temporary allocation before reading GetLastError.
            SetLastError(ERROR_SUCCESS);
            let raw = CreateMutexW(null(), 0, name.as_ptr());
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let owned = Kernel::new(raw)?;
            if exists {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "lite-shell already running in this session",
                ));
            }
            let stop = Kernel::new(CreateEventW(null(), 1, 0, wide(STOP).as_ptr()))?;
            if WaitForSingleObject(stop.0, 0) != WAIT_TIMEOUT {
                return Err(problem("previous session still restoring; retry shortly"));
            }
            Ok(Self {
                _mutex: owned,
                stop,
            })
        }
    }
    pub fn stop_requested(&self) -> bool {
        CTRL.load(Ordering::Relaxed)
            || unsafe { WaitForSingleObject(self.stop.0, 0) != WAIT_TIMEOUT }
    }
}
/// Explain a rejected duplicate start to desktop users (which may have no
/// console). Call only before creating a bar, guard or reserving work area:
/// this process owns no taskbar state, so its informational modal dialog
/// cannot block cleanup of the already-running instance.
pub fn notify_instance_busy() {
    let title = wide("LiteShell is already running");
    let message = wide("LiteShell is already running in this Windows session. Use Exit on its bar to close it. If you need to restore the Windows taskbar, run lite-shell --restore.");
    unsafe {
        MessageBoxW(
            null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}
pub struct CtrlHandler(());
unsafe extern "system" fn ctrl(kind: u32) -> BOOL {
    if kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT {
        CTRL.store(true, Ordering::Relaxed);
        1
    } else {
        0
    }
}
pub fn install_ctrl_handler() -> io::Result<CtrlHandler> {
    win(unsafe { SetConsoleCtrlHandler(Some(ctrl), 1) })?;
    Ok(CtrlHandler(()))
}
impl Drop for CtrlHandler {
    fn drop(&mut self) {
        unsafe {
            SetConsoleCtrlHandler(Some(ctrl), 0);
        }
    }
}

pub fn is_local_drive_letter(letter: u8) -> bool {
    if !letter.is_ascii_alphabetic() {
        return false;
    }
    let path = [letter.to_ascii_uppercase() as u16, 58, 92, 0];
    matches!(unsafe { GetDriveTypeW(path.as_ptr()) }, 2 | 3 | 5 | 6) // removable, fixed, optical, RAM
}
/// The physical layout at the time replacement is armed. Ignore rcWork (our
/// own transient reservation changes it) and DPI metrics. EnumDisplayMonitors is synchronous;
/// the callback captures only monitor device, physical rectangle and primary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayTopology(Vec<Monitor>);
impl DisplayTopology {
    pub fn capture() -> io::Result<Self> {
        unsafe extern "system" fn callback(h: HMONITOR, _: HDC, _: *mut RECT, ctx: LPARAM) -> BOOL {
            let list = unsafe { &mut *(ctx as *mut Vec<Monitor>) };
            if list.len() >= MAX_MONITORS {
                return 0;
            }
            let mut info: MONITORINFOEXW = unsafe { zeroed() };
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if unsafe { GetMonitorInfoW(h, &mut info.monitorInfo) } == 0 {
                return 0;
            }
            let end = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let r = info.monitorInfo.rcMonitor;
            list.push(Monitor {
                device: info.szDevice[..end].to_vec(),
                rect: (r.left, r.top, r.right, r.bottom),
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
            1
        }
        let mut monitors = Vec::new();
        if unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(callback),
                &mut monitors as *mut Vec<Monitor> as LPARAM,
            )
        } == 0
        {
            return Err(problem("cannot capture current monitor topology"));
        }
        canonical(monitors)
            .map(Self)
            .ok_or_else(|| problem("ambiguous monitor topology"))
    }
    pub fn unchanged(&self) -> io::Result<bool> {
        Ok(*self == Self::capture()?)
    }
}

fn enumerate() -> Vec<isize> {
    unsafe extern "system" fn cb(hwnd: HWND, ctx: LPARAM) -> BOOL {
        // EnumWindows is synchronous; ctx is a live and exclusively borrowed Vec.
        unsafe { &mut *(ctx as *mut Vec<isize>) }.push(hwnd as isize);
        1
    }
    let mut out = Vec::new();
    unsafe {
        EnumWindows(Some(cb), &mut out as *mut Vec<isize> as LPARAM);
    }
    out
}
fn classname(h: HWND) -> String {
    let mut b = [0; 256];
    let n = unsafe { GetClassNameW(h, b.as_mut_ptr(), b.len() as i32) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}
fn pid(h: HWND) -> u32 {
    let mut p = 0;
    unsafe { GetWindowThreadProcessId(h, &mut p) };
    p
}
fn image(proc: HANDLE) -> io::Result<OsString> {
    let mut b = vec![0; 32768];
    let mut n = b.len() as u32;
    win(unsafe { QueryFullProcessImageNameW(proc, 0, b.as_mut_ptr(), &mut n) })?;
    Ok(OsString::from_wide(&b[..n as usize]))
}
fn explorer_path() -> io::Result<std::path::PathBuf> {
    let mut b = vec![0; 32768];
    let n = unsafe { GetWindowsDirectoryW(b.as_mut_ptr(), b.len() as u32) } as usize;
    if n == 0 || n >= b.len() {
        return Err(problem("GetWindowsDirectoryW failed"));
    }
    Ok(std::path::PathBuf::from(OsString::from_wide(&b[..n])).join("explorer.exe"))
}
#[derive(Clone, Copy)]
struct Tray {
    hw: isize,
    owner: u32,
}
impl Tray {
    fn is_primary(&self) -> bool {
        classname(self.hw as HWND) == "Shell_TrayWnd"
    }
    /// Ok(false) means the original identity is gone or no longer an
    /// Explorer tray. An error means a surviving candidate could not be
    /// authenticated; emergency recovery must not silently count that as OK.
    fn still_same(&self) -> io::Result<bool> {
        let h = self.hw as HWND;
        if unsafe { IsWindow(h) } == 0 {
            return Ok(false);
        }
        let current_pid = pid(h);
        if current_pid == 0 {
            return Err(problem("could not identify surviving tray owner"));
        }
        if current_pid != self.owner {
            return Ok(false);
        }
        let class = classname(h);
        if class.is_empty() {
            return Err(problem("could not identify surviving tray class"));
        }
        if !matches!(class.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return Ok(false);
        }
        let p =
            Kernel::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, self.owner) })?;
        let (actual, expected) = (image(p.0)?, explorer_path()?);
        Ok(actual
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected.to_string_lossy()))
    }
    fn is_live(&self) -> bool {
        matches!(self.still_same(), Ok(true))
    }
    fn show(&self, mode: i32) -> io::Result<()> {
        if self.still_same()? {
            win(unsafe { ShowWindowAsync(self.hw as HWND, mode) })
        } else {
            Ok(())
        }
    }
}
fn trays(visible_only: bool, include_secondary: bool) -> Vec<Tray> {
    enumerate()
        .into_iter()
        .filter_map(|hw| {
            let h = hw as HWND;
            if !allows_class(&classname(h), include_secondary) {
                return None;
            }
            let t = Tray { hw, owner: pid(h) };
            (t.is_live() && (!visible_only || unsafe { IsWindowVisible(h) != 0 })).then_some(t)
        })
        .collect()
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowItem {
    pub id: isize,
    /// PID captured with the HWND; reject stale/reused handles before actions.
    pub pid: u32,
    pub title: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    Toggle,
    Minimize,
    Restore,
    Close,
}
fn eligible(h: HWND) -> bool {
    unsafe {
        if h.is_null()
            || IsWindow(h) == 0
            || IsWindowVisible(h) == 0
            || pid(h) == std::process::id()
        {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0
            || (!GetWindow(h, GW_OWNER).is_null() && ex & WS_EX_APPWINDOW == 0)
        {
            return false;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED as _,
            &mut cloaked as *mut u32 as *mut c_void,
            4,
        ) >= 0
            && cloaked != 0
        {
            return false;
        }
        !matches!(
            classname(h).as_str(),
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
        )
    }
}
pub fn windows() -> Vec<WindowItem> {
    enumerate()
        .into_iter()
        .filter_map(|id| {
            let h = id as HWND;
            let owner = pid(h);
            if owner == 0 || !eligible(h) {
                return None;
            }
            let n = unsafe { GetWindowTextLengthW(h) }.clamp(0, 1023);
            if n == 0 {
                return None;
            }
            let mut b = vec![0; n as usize + 1];
            let actual = unsafe { GetWindowTextW(h, b.as_mut_ptr(), n + 1) };
            (actual > 0 && pid(h) == owner).then(|| WindowItem {
                id,
                pid: owner,
                title: String::from_utf16_lossy(&b[..actual.max(0) as usize]),
            })
        })
        .collect()
}
/// Perform an explicit user gesture against a fresh, eligible task snapshot.
/// HWND values are borrowed, not owned. Do not allow a stale saved ID to
/// become an action against a different process after handle recycling.
pub fn window_action(id: isize, expected_pid: u32, action: WindowAction) -> io::Result<()> {
    let h = id as HWND;
    if !eligible(h) || !owner_matches(expected_pid, pid(h)) {
        return Err(problem(
            "window no longer eligible or its owner has changed",
        ));
    }
    unsafe {
        match action {
            WindowAction::Close => {
                // Ask the program to close gracefully. It may decline, prompt
                // to save, be busy, or be protected by UIPI. Never kill it.
                win(PostMessageW(h, WM_CLOSE, 0, 0))?;
                return Ok(());
            }
            WindowAction::Minimize => return win(ShowWindowAsync(h, SW_MINIMIZE)),
            WindowAction::Toggle if GetForegroundWindow() == h && IsIconic(h) == 0 => {
                return win(ShowWindowAsync(h, SW_MINIMIZE))
            }
            WindowAction::Restore | WindowAction::Toggle => {}
        }
        if IsIconic(h) != 0 {
            win(ShowWindowAsync(h, SW_RESTORE))?;
        }
        // Windows enforces foreground activation rights. Do not send synthetic
        // key presses or attach another thread merely to override that policy.
        if !eligible(h) || !owner_matches(expected_pid, pid(h)) {
            return Err(problem("window changed while restoring"));
        }
        if SetForegroundWindow(h) == 0 {
            return Err(problem("foreground activation declined"));
        }
    }
    Ok(())
}
fn verify_parent_id(p: u32) -> io::Result<()> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let snap = Kernel::new(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut e: PROCESSENTRY32W = unsafe { zeroed() };
    e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut more = unsafe { Process32FirstW(snap.0, &mut e) };
    while more != 0 {
        if e.th32ProcessID == std::process::id() {
            return if e.th32ParentProcessID == p {
                Ok(())
            } else {
                Err(problem("watchdog parent mismatch"))
            };
        }
        more = unsafe { Process32NextW(snap.0, &mut e) };
    }
    Err(problem("cannot authenticate watchdog parent"))
}
fn open_event(name: &str, access: u32) -> io::Result<Kernel> {
    let name = wide(name);
    Kernel::new(unsafe { OpenEventW(access, 0, name.as_ptr()) })
}
fn pipe_bytes(h: HANDLE) -> io::Result<usize> {
    let mut n = 0;
    win(unsafe { PeekNamedPipe(h, null_mut(), 0, null_mut(), &mut n, null_mut()) })?;
    Ok(n as usize)
}
fn read_by<T: AsRawHandle + Read>(r: &mut T, mut buf: &mut [u8], until: Instant) -> io::Result<()> {
    while !buf.is_empty() {
        if Instant::now() >= until {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "watchdog handshake expired",
            ));
        }
        let n = pipe_bytes(r.as_raw_handle() as HANDLE)?;
        if n == 0 {
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        let k = n.min(buf.len());
        let n = r.read(&mut buf[..k])?;
        if n == 0 {
            return Err(problem("watchdog pipe closed"));
        }
        buf = &mut buf[n..];
    }
    Ok(())
}
fn restore_windows(items: &[Tray]) -> io::Result<()> {
    // Do not let a hung Explorer block graceful shutdown indefinitely; try every bar.
    let mut error = None;
    for t in items {
        if let Err(e) = t.show(SW_SHOWNA) {
            error = Some(e)
        }
    }
    let until = Instant::now() + Duration::from_millis(900);
    while items.iter().any(|t| match t.still_same() {
        Ok(true) => unsafe { IsWindowVisible(t.hw as HWND) == 0 },
        Ok(false) => false,
        Err(_) => true, // Cannot confirm exact restoration of this candidate.
    }) {
        if Instant::now() >= until {
            return Err(problem(
                "Explorer did not confirm visibility; use --restore after Explorer responds",
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
    error.map_or(Ok(()), Err)
}

#[path = "recovery.rs"]
mod recovery;
use recovery::{Journal, Record};

fn require_pm_v2() -> io::Result<()> {
    let target = DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2;
    if unsafe { AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), target) } == 0 {
        unsafe {
            SetProcessDpiAwarenessContext(target);
        }
    }
    if unsafe { AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), target) } == 0 {
        return Err(problem(
            "physical work area requires per-monitor-v2 DPI awareness",
        ));
    }
    Ok(())
}
struct Undo<'a> {
    journal: Option<Journal>,
    touched: bool,
    ack: &'a Kernel,
}
impl Undo<'_> {
    fn record(&self) -> &Record {
        &self.journal.as_ref().expect("armed journal").record
    }
}
impl Drop for Undo<'_> {
    fn drop(&mut self) {
        if let Some(j) = self.journal.take() {
            let result = if self.touched {
                j.restore()
            } else {
                j.discard_unapplied()
            };
            if result.is_ok() {
                unsafe {
                    SetEvent(self.ack.0);
                }
            } else if let Err(e) = result {
                let _ = writeln!(io::stderr().lock(), "Recovery not confirmed: {e}");
            }
        }
    }
}

fn reply_error(writer: &mut impl Write, error: &io::Error) {
    let msg = error.to_string();
    let n = msg.len().min(512);
    let _ = writer.write_all(b"E");
    let _ = writer.write_all(&(n as u16).to_le_bytes());
    let _ = writer.write_all(&msg.as_bytes()[..n]);
    let _ = writer.flush();
}
fn read_status<R: AsRawHandle + Read>(r: &mut R, expected: u8, until: Instant) -> io::Result<()> {
    let mut tag = [0];
    read_by(r, &mut tag, until)?;
    if tag == [expected] {
        return Ok(());
    }
    if tag == *b"E" {
        let mut n = [0; 2];
        read_by(r, &mut n, until)?;
        let n = u16::from_le_bytes(n) as usize;
        if n > 512 {
            return Err(problem("invalid watchdog diagnostic"));
        }
        let mut msg = vec![0; n];
        read_by(r, &mut msg, until)?;
        return Err(io::Error::other(format!(
            "watchdog: {}",
            String::from_utf8_lossy(&msg)
        )));
    }
    Err(problem("invalid watchdog status"))
}
/// Authenticated guard owns recovery journal and the only normal SETWORKAREA
/// path. Parent receives a READY snapshot before allowing the guard to mutate.
pub fn run_watchdog(parent_pid: u32) -> io::Result<()> {
    verify_parent_id(parent_pid)?;
    let parent = Kernel::new(unsafe {
        OpenProcess(SYNC | PROCESS_QUERY_LIMITED_INFORMATION, 0, parent_pid)
    })?;
    if image(parent.0)? != image(unsafe { GetCurrentProcess() })? {
        return Err(problem("unexpected watchdog parent image"));
    }
    let name = wide(SINGLE);
    let _lease = Kernel::new(unsafe { OpenMutexW(SYNC, 0, name.as_ptr()) })?;
    let stop = open_event(STOP, SYNC)?;
    let name = wide(ACK);
    unsafe {
        SetLastError(ERROR_SUCCESS);
    }
    let raw = unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) };
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let ack = Kernel::new(raw)?;
    if existed {
        return Err(problem("previous recovery confirmation is still in use"));
    }
    let mut input = io::stdin();
    let mut writer = io::stdout();
    if unsafe { GetFileType(input.as_raw_handle() as _) } != 3
        || unsafe { GetFileType(writer.as_raw_handle() as _) } != 3
    {
        return Err(problem("private pipes required"));
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut hello = [0; 4];
    read_by(&mut input, &mut hello, deadline)?;
    if parse_handshake(&hello) != Some(false) {
        return Err(problem("primary-only watchdog protocol required"));
    }
    let mut request = [0u8; 5];
    read_by(&mut input, &mut request, deadline)?;
    let bottom = match request[0] {
        0 => false,
        1 => true,
        _ => return Err(problem("invalid dock edge")),
    };
    let height = i32::from_le_bytes(request[1..5].try_into().unwrap());
    if !(1..=512).contains(&height) {
        return Err(problem("invalid dock reservation height"));
    }
    let preflight = (|| -> io::Result<(Tray, Journal)> {
        require_pm_v2()?;
        let topology = DisplayTopology::capture()?;
        let items = trays(true, false);
        if !valid_ready(false, items.iter().map(Tray::is_primary)) || items.len() != 1 {
            return Err(problem(
                "one visible authenticated primary Explorer tray required",
            ));
        }
        let t = items[0];
        let record = Record::capture(t, topology, bottom, height)?;
        Ok((t, Journal::create(record)?))
    })();
    let (t, journal) = match preflight {
        Ok(x) => x,
        Err(e) => {
            reply_error(&mut writer, &e);
            return Err(e);
        }
    };
    // File is durable, private, locked and bounded before parent can say GO.
    let mut undo = Undo {
        journal: Some(journal),
        touched: false,
        ack: &ack,
    };
    writer.write_all(b"R")?;
    writer.write_all(&(t.hw as i64).to_le_bytes())?;
    writer.write_all(&t.owner.to_le_bytes())?;
    writer.flush()?;
    let mut go = [0];
    read_by(&mut input, &mut go, deadline)?;
    if go != *b"H"
        || unsafe {
            WaitForSingleObject(parent.0, 0) != WAIT_TIMEOUT
                || WaitForSingleObject(stop.0, 0) != WAIT_TIMEOUT
        }
    {
        return Err(problem("watchdog cancelled before mutation"));
    }
    let active = (|| -> io::Result<()> {
        undo.record().verify_before_hide()?;
        undo.touched = true; // Even an interrupted hide is now recovery-owned.
        t.show(SW_HIDE)?;
        let until = Instant::now() + Duration::from_millis(900);
        while !t.is_live() || unsafe { IsWindowVisible(t.hw as HWND) } != 0 {
            if Instant::now() >= until {
                return Err(problem("Explorer did not confirm hide; restoring"));
            }
            thread::sleep(Duration::from_millis(20));
        }
        if unsafe {
            WaitForSingleObject(parent.0, 0) != WAIT_TIMEOUT
                || WaitForSingleObject(stop.0, 0) != WAIT_TIMEOUT
        } {
            return Err(problem("replacement cancelled during hide"));
        }
        undo.record().apply()?;
        Ok(())
    })();
    if let Err(e) = active {
        reply_error(&mut writer, &e);
        return Err(e);
    }
    writer.write_all(b"A")?;
    writer.flush()?;
    let handles = [parent.0, stop.0];
    let mut next = Instant::now() + Duration::from_secs(1);
    loop {
        if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 250) } != WAIT_TIMEOUT
            || !matches!(pipe_bytes(input.as_raw_handle() as _), Ok(0))
        {
            break;
        }
        // Honor Explorer reappearing, never rehide it.
        if unsafe { IsWindow(t.hw as HWND) == 0 || IsWindowVisible(t.hw as HWND) != 0 }
            || pid(t.hw as HWND) != t.owner
        {
            break;
        }
        if Instant::now() >= next {
            if !undo.record().healthy() {
                break;
            }
            next = Instant::now() + Duration::from_secs(1);
        }
    }
    drop(undo);
    if unsafe { WaitForSingleObject(ack.0, 0) } == WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err(problem(
            "work-area/tray recovery not confirmed; use --restore",
        ))
    }
}

pub struct Replacement {
    child: Child,
    input: Option<ChildStdin>,
    record: Option<Record>,
    go: bool,
    finished: bool,
}
impl Replacement {
    pub fn arm(hide_secondary: bool, bottom: bool, physical_height: i32) -> io::Result<Self> {
        if hide_secondary {
            return Err(problem(
                "direct work-area replacement is primary-only; set hide_secondary=false",
            ));
        }
        if !(1..=512).contains(&physical_height) {
            return Err(problem("invalid reservation height"));
        }
        require_pm_v2()?;
        let topology = DisplayTopology::capture()?;
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--watchdog")
            .arg(std::process::id().to_string())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut reader = child
            .stdout
            .take()
            .ok_or_else(|| problem("watchdog stdout unavailable"))?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| problem("watchdog stdin unavailable"))?;
        let mut s = Self {
            child,
            input: Some(input),
            record: None,
            go: false,
            finished: false,
        };
        let until = Instant::now() + Duration::from_secs(7);
        let w = s.input.as_mut().expect("private watchdog pipe");
        w.write_all(handshake_tag(false))?;
        w.write_all(&[u8::from(bottom)])?;
        w.write_all(&physical_height.to_le_bytes())?;
        read_status(&mut reader, b'R', until)?;
        let mut hw = [0; 8];
        read_by(&mut reader, &mut hw, until)?;
        let mut owner = [0; 4];
        read_by(&mut reader, &mut owner, until)?;
        let t = Tray {
            hw: i64::from_le_bytes(hw) as isize,
            owner: u32::from_le_bytes(owner),
        };
        if !t.is_live() || !t.is_primary() {
            return Err(problem("Explorer changed before hide"));
        }
        // Guard's exclusive private file is not caller-specified. Capture
        // and independently authenticate exact original/target before GO,
        // preserving an in-memory snapshot for a guard-only crash.
        let record = Journal::parent_snapshot()?;
        if !record.agrees(t, &topology, bottom, physical_height) {
            return Err(problem("watchdog snapshot disagrees"));
        }
        record.verify_before_hide()?;
        s.record = Some(record);
        s.go = true;
        s.input
            .as_mut()
            .expect("private watchdog pipe")
            .write_all(b"H")?;
        read_status(&mut reader, b'A', until)?;
        if !s.healthy() {
            return Err(problem(
                "watchdog failed to confirm exact work-area reservation",
            ));
        }
        Ok(s)
    }
    pub fn reserved_bounds(&self) -> (i32, i32, i32, i32) {
        self.record
            .as_ref()
            .expect("armed primary reservation")
            .strip()
    }
    pub fn healthy(&self) -> bool {
        (unsafe { WaitForSingleObject(self.child.as_raw_handle() as _, 0) == WAIT_TIMEOUT })
            && self.record.as_ref().is_some_and(Record::healthy)
    }
    pub fn finish(mut self) -> io::Result<()> {
        self.close()
    }
    fn close(&mut self) -> io::Result<()> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        drop(self.input.take());
        if let Ok(e) = open_event(STOP, EVENT_MODIFY_STATE) {
            unsafe {
                SetEvent(e.0);
            }
        }
        let until = Instant::now() + Duration::from_secs(5);
        let exited = loop {
            match self.child.try_wait() {
                Ok(Some(st)) if st.success() => return Ok(()),
                Ok(Some(_)) => break true,
                Err(_) => break false,
                Ok(None) if Instant::now() >= until => break false,
                _ => thread::sleep(Duration::from_millis(20)),
            }
        };
        // Never race a possibly still-writing guard. A terminated guard's
        // recovery uses the authenticated pre-GO memory snapshot and agrees
        // with the private file (or can verify original state without it).
        if !exited {
            return Err(problem(
                "watchdog has not confirmed exit; retry --restore; restart Explorer if necessary",
            ));
        }
        if self.go {
            let expected = self
                .record
                .as_ref()
                .ok_or_else(|| problem("missing pre-GO snapshot"))?;
            recovery::recover(Some(expected))?;
        } else {
            return Err(problem("watchdog exited before GO (no mutation authorized); if a recovery journal remains, use explicit --restore"));
        }
        Ok(())
    }
}
impl Drop for Replacement {
    fn drop(&mut self) {
        if let Err(e) = self.close() {
            let _=writeln!(io::stderr().lock(),"Work-area/taskbar restoration not confirmed: {e}. Run lite-shell --restore, or restart Windows Explorer from Task Manager.");
        }
    }
}

/// A live session is stopped; otherwise explicit recovery may use only a
/// verified same-logon journal. No journal or stale journal is never a
/// reason to guess a full-screen work area or clear another app's margins.
pub fn emergency_restore() -> io::Result<()> {
    require_pm_v2()?;
    recovery::ensure_scope()?;
    let ack = open_event(ACK, SYNC);
    match open_event(STOP, EVENT_MODIFY_STATE) {
        Ok(stop) => {
            win(unsafe { SetEvent(stop.0) })?;
            let until = Instant::now() + Duration::from_secs(8);
            let name = wide(SINGLE);
            loop {
                match Kernel::new(unsafe { OpenMutexW(SYNC, 0, name.as_ptr()) }) {
                    Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => break,
                    Err(e) => return Err(e),
                    Ok(m) => drop(m),
                }
                if Instant::now() >= until {
                    return Err(problem("Restore requested but lite-shell has not exited. Close it and retry --restore."));
                }
                thread::sleep(Duration::from_millis(25));
            }
            let confirmed = ack
                .as_ref()
                .is_ok_and(|a| unsafe { WaitForSingleObject(a.0, 0) } == WAIT_OBJECT_0);
            if confirmed {
                return Ok(());
            }
            // A killed guard may have lost its ACK object; do not infer
            // exact recovery. Release old signaled event handles before
            // serializing a fresh explicit repair against any new session.
            drop(ack);
            drop(stop);
            return recover_without_instance();
        }
        Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => {}
        Err(e) => return Err(e),
    }
    recover_without_instance()
}
fn recover_without_instance() -> io::Result<()> {
    let _repair_lease = Instance::acquire()?;
    match recovery::recover(None) {
        Ok(true) => Ok(()),
        Ok(false) => {
            // Last-resort visibility only; there is no trustworthy work
            // rectangle to write. Do not touch secondary taskbars.
            let all = trays(false, false);
            if all.is_empty() {
                return Err(problem(
                    "No trusted Explorer tray. Restart Windows Explorer from Task Manager.",
                ));
            }
            restore_windows(&all)?;
            let _=writeln!(io::stderr().lock(),"No recovery journal: primary taskbar visibility restored only. No work area was guessed. Restart Windows Explorer if maximized windows still have incorrect margins.");
            Ok(())
        }
        Err(e) => {
            // Explicit emergency request authorizes re-showing the current
            // trusted primary tray, NOT writing stale/unknown coordinates.
            let all = trays(false, false);
            let visibility = if all.is_empty() {
                Err(problem("no trusted primary tray"))
            } else {
                restore_windows(&all)
            };
            let suffix = if visibility.is_ok() {
                "Primary tray visibility restored only."
            } else {
                "Could not confirm primary tray visibility."
            };
            Err(io::Error::other(format!("{e}. {suffix} Work area was not guessed; if stale, restart Windows Explorer, inspect the retained recovery journal in LocalAppData and remove it only after recovery is confirmed.")))
        }
    }
}
