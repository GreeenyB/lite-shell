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
use crate::guard_protocol::{self as protocol, Ready, Request, MAX_FRAME};
use crate::policy::{allows_class, valid_ready};
use crate::topology::{canonical, Monitor, MAX_MONITORS};
use std::{
    ffi::{c_void, OsString},
    fs::File,
    io::{self, Read, Write},
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    Storage::FileSystem::{GetDriveTypeW, GetFileType, ReadFile, WriteFile, FILE_TYPE_PIPE},
    System::{
        Console::*,
        Pipes::{CreatePipe, PeekNamedPipe},
        SystemInformation::GetWindowsDirectoryW,
        Threading::*,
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
// Explicit synchronous pipes avoid two incompatible transport layers:
// Rust Stdin is internally buffered, and std ChildStdout/ChildStdin may
// use asynchronous (OVERLAPPED) handles. Never mix either with raw peek/read.
fn sync_pipe() -> io::Result<(Kernel, Kernel)> {
    let mut r = null_mut();
    let mut w = null_mut();
    // Null SECURITY_ATTRIBUTES: parent endpoints are non-inheritable.
    // Per-phase maximum frame 515 bytes; request a 4096-byte buffer
    // (Windows treats nSize as a hint). The cooperative peer reads each
    // frame before sending the next; no arbitrary or unbounded writes.
    win(unsafe { CreatePipe(&mut r, &mut w, null(), 4096) })?;
    Ok((Kernel::new(r)?, Kernel::new(w)?))
}
fn child_stdio(k: Kernel) -> Stdio {
    // Transfer only the designated child-end handle. Rust Command supplies
    // its inheritable duplicate; Command drops immediately after spawn.
    let h = k.0;
    std::mem::forget(k);
    Stdio::from(unsafe { File::from_raw_handle(h as _) })
}
fn pipe_bytes(h: HANDLE) -> io::Result<usize> {
    let mut n = 0;
    win(unsafe { PeekNamedPipe(h, null_mut(), 0, null_mut(), &mut n, null_mut()) })?;
    Ok(n as usize)
}
fn peer_exit(peer: HANDLE) -> Option<u32> {
    if peer.is_null() || unsafe { WaitForSingleObject(peer, 0) } != WAIT_OBJECT_0 {
        return None;
    }
    let mut code = 0;
    (unsafe { GetExitCodeProcess(peer, &mut code) } != 0).then_some(code)
}
fn phase<T>(name: &str, peer: HANDLE, r: io::Result<T>) -> io::Result<T> {
    r.map_err(|e| {
        let suffix = peer_exit(peer).map_or_else(String::new, |code| {
            format!(" (peer exit code 0x{code:08x})")
        });
        io::Error::new(e.kind(), format!("{name}: {e}{suffix}"))
    })
}
fn pipe_read_error(e: io::Error) -> io::Error {
    if matches!(e.raw_os_error(), Some(109 | 232 | 233)) {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("private pipe closed: {e}"),
        )
    } else {
        e
    }
}
struct PipeReader {
    h: HANDLE,
    peer: HANDLE,
    stop: HANDLE,
    until: Instant,
}
impl Read for PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if !self.stop.is_null() && unsafe { WaitForSingleObject(self.stop, 0) } != WAIT_TIMEOUT
            {
                return Err(problem("watchdog handshake cancelled"));
            }
            if Instant::now() >= self.until {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "watchdog handshake expired",
                ));
            }
            let available = pipe_bytes(self.h).map_err(pipe_read_error)?;
            if available > 0 {
                // Sole reader. Exactly the lesser of available bytes and
                // remaining frame size; ReadFile can't read ahead or wait
                // for bytes held only in a separate user-space buffer.
                let k = available.min(buf.len()).min(MAX_FRAME);
                let mut got = 0;
                win(unsafe { ReadFile(self.h, buf.as_mut_ptr(), k as u32, &mut got, null_mut()) })
                    .map_err(pipe_read_error)?;
                if got == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "private pipe reached EOF",
                    ));
                }
                if got as usize > k {
                    return Err(problem("invalid private pipe read count"));
                }
                return Ok(got as usize);
            }
            if peer_exit(self.peer).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "peer exited before next protocol frame",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}
struct PipeWriter(HANDLE);
impl Write for PipeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(MAX_FRAME);
        let mut written = 0;
        win(unsafe { WriteFile(self.0, buf.as_ptr(), n as u32, &mut written, null_mut()) })
            .map_err(pipe_read_error)?;
        if written == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "private pipe zero-byte write",
            ));
        }
        if written as usize > n {
            return Err(problem("invalid private pipe write count"));
        }
        Ok(written as usize)
    }
    // Synchronous WriteFile has already transferred to the kernel pipe.
    // FlushFileBuffers may block on the reader: no buffered flush here.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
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

/// Authenticated guard owns recovery journal and the only normal SETWORKAREA
/// path. Parent receives a READY snapshot before allowing the guard to mutate.
pub fn run_watchdog(parent_pid: u32) -> io::Result<()> {
    // Borrowed child ends of our parent's explicit sync pipes; no buffered
    // standard-stream reader/writer and no ownership transfer/close here.
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let output = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if input.is_null()
        || output.is_null()
        || unsafe { GetFileType(input) } != FILE_TYPE_PIPE
        || unsafe { GetFileType(output) } != FILE_TYPE_PIPE
    {
        return Err(problem("private synchronous watchdog pipes required"));
    }
    let mut writer = PipeWriter(output);
    let auth = (|| -> io::Result<(Kernel, Kernel, Kernel, Kernel)> {
        verify_parent_id(parent_pid)?;
        let parent = Kernel::new(unsafe {
            OpenProcess(SYNC | PROCESS_QUERY_LIMITED_INFORMATION, 0, parent_pid)
        })?;
        if image(parent.0)? != image(unsafe { GetCurrentProcess() })? {
            return Err(problem("unexpected watchdog parent image"));
        }
        let name = wide(SINGLE);
        let lease = Kernel::new(unsafe { OpenMutexW(SYNC, 0, name.as_ptr()) })?;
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
        Ok((parent, lease, stop, ack))
    })();
    let (parent, _lease, stop, ack) = match auth {
        Ok(x) => x,
        Err(e) => {
            let _ = protocol::write_error(&mut writer, &e);
            return Err(e);
        }
    };
    let request = phase(
        "read request",
        parent.0,
        Request::read_from(&mut PipeReader {
            h: input,
            peer: parent.0,
            stop: stop.0,
            until: Instant::now() + Duration::from_secs(6),
        }),
    );
    let request = match request {
        Ok(x) => x,
        Err(e) => {
            let _ = protocol::write_error(&mut writer, &e);
            return Err(e);
        }
    };
    let Request { bottom, height } = request;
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
            let _ = protocol::write_error(&mut writer, &e);
            return Err(e);
        }
    };
    // File is durable, private, locked and bounded before parent can say GO.
    let mut undo = Undo {
        journal: Some(journal),
        touched: false,
        ack: &ack,
    };
    phase(
        "send READY",
        parent.0,
        writer.write_all(
            &Ready {
                hwnd: t.hw as i64,
                pid: t.owner,
            }
            .encode(),
        ),
    )?;
    let gate = phase(
        "await GO",
        parent.0,
        protocol::read_go(&mut PipeReader {
            h: input,
            peer: parent.0,
            stop: stop.0,
            until: Instant::now() + Duration::from_secs(6),
        }),
    );
    if let Err(e) = gate {
        let _ = protocol::write_error(&mut writer, &e);
        return Err(e);
    }
    if unsafe {
        WaitForSingleObject(parent.0, 0) != WAIT_TIMEOUT
            || WaitForSingleObject(stop.0, 0) != WAIT_TIMEOUT
    } {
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
        let _ = protocol::write_error(&mut writer, &e);
        return Err(e);
    }
    phase("send ACTIVE", parent.0, writer.write_all(b"A"))?;
    let handles = [parent.0, stop.0];
    let mut next = Instant::now() + Duration::from_secs(1);
    loop {
        if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 250) } != WAIT_TIMEOUT
            || !matches!(pipe_bytes(input), Ok(0))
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
    input: Option<Kernel>,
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
        if !(0..=512).contains(&physical_height) {
            return Err(problem("invalid reservation height"));
        }
        require_pm_v2()?;
        let topology = DisplayTopology::capture()?;
        let request = Request::new(bottom, physical_height)?;
        let stop = open_event(STOP, SYNC)?;
        // Child reads the first pipe, writes the second. Parent retains
        // only writer/reader endpoints; Command drops child-end files as
        // the spawn expression completes, including on error.
        let (child_in, parent_out) = sync_pipe()?;
        let (parent_in, child_out) = sync_pipe()?;
        let child = Command::new(std::env::current_exe()?)
            .arg("--watchdog")
            .arg(std::process::id().to_string())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(child_stdio(child_in))
            .stdout(child_stdio(child_out))
            .stderr(Stdio::null())
            .spawn()?;
        let peer = child.as_raw_handle() as HANDLE;
        let mut s = Self {
            child,
            input: Some(parent_out),
            record: None,
            go: false,
            finished: false,
        };
        phase(
            "send request",
            peer,
            PipeWriter(s.input.as_ref().expect("owned pipe").0).write_all(&request.encode()),
        )?;
        let ready = phase(
            "await READY",
            peer,
            Ready::read_from(&mut PipeReader {
                h: parent_in.0,
                peer,
                stop: stop.0,
                until: Instant::now() + Duration::from_secs(10),
            }),
        )?;
        let t = Tray {
            hw: isize::try_from(ready.hwnd).map_err(|_| problem("invalid watchdog HWND"))?,
            owner: ready.pid,
        };
        if !t.is_live() || !t.is_primary() {
            return Err(problem("Explorer changed before hide"));
        }
        // Guard's exclusive private file is not caller-specified. Capture
        // and independently authenticate exact original/target before GO,
        // preserving an in-memory snapshot for a guard-only crash.
        let record = phase("validate READY journal", peer, Journal::parent_snapshot())?;
        if !record.agrees(t, &topology, bottom, physical_height) {
            return Err(problem(
                "validate READY journal: watchdog snapshot disagrees",
            ));
        }
        phase("validate READY journal", peer, record.verify_before_hide())?;
        s.record = Some(record);
        // Mark possible mutation before sending one-byte GO. Any uncertain
        // write/ack takes the authenticated recovery path.
        s.go = true;
        phase(
            "send GO",
            peer,
            PipeWriter(s.input.as_ref().expect("owned pipe").0).write_all(b"H"),
        )?;
        phase(
            "await ACTIVE",
            peer,
            protocol::read_active(&mut PipeReader {
                h: parent_in.0,
                peer,
                stop: stop.0,
                until: Instant::now() + Duration::from_secs(8),
            }),
        )?;
        if !s.healthy() {
            return Err(problem(
                "watchdog failed to confirm exact work-area reservation",
            ));
        }
        Ok(s)
    }
    /// Actual owned strip, absent in explicit zero-height auto-hide mode.
    /// The caller must not mistake overlay placement bounds for reservation.
    pub fn reserved_bounds(&self) -> Option<(i32, i32, i32, i32)> {
        self.record
            .as_ref()
            .expect("armed primary reservation")
            .strip()
    }
    /// Physical primary rectangle available for dock placement: reserved
    /// strip in normal mode, reclaimed base area in auto-hide mode.
    pub fn placement_bounds(&self) -> (i32, i32, i32, i32) {
        self.record
            .as_ref()
            .expect("armed primary reservation")
            .placement_bounds()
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
                Ok(Some(st)) => break Some(st),
                Err(_) => break None,
                Ok(None) if Instant::now() >= until => break None,
                _ => thread::sleep(Duration::from_millis(20)),
            }
        };
        // Never race a possibly still-writing guard. A terminated guard's
        // recovery uses the authenticated pre-GO memory snapshot and agrees
        // with the private file (or can verify original state without it).
        let Some(exit_status) = exited else {
            return Err(problem(
                "watchdog has not confirmed exit; retry --restore; restart Explorer if necessary",
            ));
        };
        if self.go {
            let expected = self
                .record
                .as_ref()
                .ok_or_else(|| problem("missing pre-GO snapshot"))?;
            recovery::recover(Some(expected))?;
        } else {
            return Err(io::Error::other(format!("watchdog {exit_status} before GO (no mutation authorized); if a recovery journal remains, use explicit --restore")));
        }
        Ok(())
    }
}
impl Drop for Replacement {
    fn drop(&mut self) {
        if let Err(e) = self.close() {
            if self.go {
                let _=writeln!(io::stderr().lock(),"Work-area/taskbar restoration not confirmed: {e}. Run lite-shell --restore, or restart Windows Explorer from Task Manager.");
            } else {
                let _ = writeln!(
                    io::stderr().lock(),
                    "Replacement cancelled before GO (no mutation authorized): {e}"
                );
            }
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
