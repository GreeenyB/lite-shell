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
//! - The AppBar HWND belongs to our UI thread. The bar must drop this
//!   reservation before destroying its HWND. Session settings remain untouched.
use crate::edges::{initial_bounds, negotiated_bounds, owner_matches};
use crate::policy::{allows_class, handshake_tag, parse_handshake, valid_ready, MAX_TRAYS};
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
    UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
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
/// own AppBar changes it) and DPI metrics. EnumDisplayMonitors is synchronous;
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
struct Undo<'a> {
    list: Vec<Tray>,
    ack: &'a Kernel,
}
impl Drop for Undo<'_> {
    fn drop(&mut self) {
        if restore_windows(&self.list).is_ok() {
            unsafe {
                SetEvent(self.ack.0);
            }
        }
    }
}

/// The helper authenticates its parent, derives targets from Explorer, and accepts
/// a fixed 5-byte handshake on a private pipe, never arbitrary HWNDs or paths.
pub fn run_watchdog(parent_pid: u32) -> io::Result<()> {
    verify_parent_id(parent_pid)?;
    let parent = Kernel::new(unsafe {
        OpenProcess(SYNC | PROCESS_QUERY_LIMITED_INFORMATION, 0, parent_pid)
    })?;
    if image(parent.0)? != image(unsafe { GetCurrentProcess() })? {
        return Err(problem("unexpected watchdog parent image"));
    }
    let _lease = Kernel::new(unsafe { OpenMutexW(SYNC, 0, wide(SINGLE).as_ptr()) })?;
    let stop = open_event(STOP, SYNC)?;
    let name = wide(ACK);
    unsafe {
        SetLastError(ERROR_SUCCESS);
    }
    let raw = unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) };
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let ack = Kernel::new(raw)?;
    if existed {
        return Err(problem(
            "prior recovery confirmation is still in use; retry shortly",
        ));
    }

    let mut input = io::stdin();
    let mut writer = io::stdout();
    if unsafe { GetFileType(input.as_raw_handle() as _) } != 3
        || unsafe { GetFileType(writer.as_raw_handle() as _) } != 3
    {
        return Err(problem("private pipes required"));
    }
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut hello = [0; 4];
    read_by(&mut input, &mut hello, deadline)?;
    let hide_secondary = parse_handshake(&hello).ok_or_else(|| problem("bad handshake"))?;
    // Request per-monitor awareness as the bar does; snapshots are compared
    // only in the same process so they never mix coordinate spaces.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let topology = DisplayTopology::capture()?;
    let items = trays(true, hide_secondary);
    if !valid_ready(hide_secondary, items.iter().map(Tray::is_primary)) {
        return Err(problem(
            "no visible primary Explorer taskbar or unsupported monitor count",
        ));
    }
    writer.write_all(&[b'R', items.len() as u8])?;
    for t in &items {
        writer.write_all(&(t.hw as i64).to_le_bytes())?;
        writer.write_all(&t.owner.to_le_bytes())?;
    }
    writer.flush()?;
    let mut go = [0];
    read_by(&mut input, &mut go, deadline)?;
    if go != *b"H"
        || unsafe {
            WaitForSingleObject(parent.0, 0) != WAIT_TIMEOUT
                || WaitForSingleObject(stop.0, 0) != WAIT_TIMEOUT
        }
    {
        return Err(problem("watchdog cancelled before hide"));
    }
    if !topology.unchanged()? {
        return Err(problem("display topology changed before hide"));
    }
    // Check all original targets while still in a non-mutating state.
    if items
        .iter()
        .any(|t| !t.is_live() || unsafe { IsWindowVisible(t.hw as HWND) == 0 })
    {
        return Err(problem("taskbar visibility changed before hide"));
    }
    let mut undo = Undo {
        list: Vec::with_capacity(items.len()),
        ack: &ack,
    };
    for t in items {
        if !t.is_live()
            || unsafe {
                IsWindowVisible(t.hw as HWND) == 0
                    || WaitForSingleObject(parent.0, 0) != WAIT_TIMEOUT
                    || WaitForSingleObject(stop.0, 0) != WAIT_TIMEOUT
            }
        {
            return Err(problem(
                "taskbar changed or replacement was cancelled during hide",
            ));
        }
        undo.list.push(t);
        t.show(SW_HIDE)?;
    }
    if !undo.list.iter().any(Tray::is_primary) {
        return Err(problem("taskbars disappeared; refusing replacement"));
    }
    let until = Instant::now() + Duration::from_millis(900);
    while undo
        .list
        .iter()
        .any(|t| !t.is_live() || unsafe { IsWindowVisible(t.hw as HWND) != 0 })
    {
        if Instant::now() >= until {
            return Err(problem("Explorer did not confirm hide; restoring"));
        }
        thread::sleep(Duration::from_millis(20));
    }
    if !topology.unchanged()? {
        return Err(problem("display topology changed during hide"));
    }
    writer.write_all(b"A")?;
    writer.flush()?;
    let handles = [parent.0, stop.0];
    let mut next_topology = Instant::now() + Duration::from_secs(1);
    loop {
        if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 250) } != WAIT_TIMEOUT
            || !matches!(pipe_bytes(input.as_raw_handle() as _), Ok(0))
        {
            break;
        }
        // Never touch a newly recreated Explorer or chase newly visible
        // trays by hiding them again. Windows may show the taskbar via a
        // settings change while lite-shell is active; honor that too.
        if undo.list.iter().any(|t| unsafe {
            IsWindow(t.hw as HWND)==0 || IsWindowVisible(t.hw as HWND)!=0
        } || pid(t.hw as HWND)!=t.owner) {
            break;
        }
        // Monitor layout changes are a fail-closed boundary even when all
        // original HWNDs still exist. No global work-area or re-hide logic.
        if Instant::now() >= next_topology {
            if !matches!(topology.unchanged(), Ok(true)) {
                break;
            }
            next_topology = Instant::now() + Duration::from_secs(1);
        }
    }
    drop(undo);
    if unsafe { WaitForSingleObject(ack.0, 0) } == WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err(problem("restore not confirmed"))
    }
}
pub struct Replacement {
    child: Child,
    input: Option<ChildStdin>,
    backup: Vec<Tray>,
    topology: DisplayTopology,
    go: bool,
    finished: bool,
}
impl Replacement {
    pub fn arm(hide_secondary: bool) -> io::Result<Self> {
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
            backup: Vec::new(),
            topology,
            go: false,
            finished: false,
        };
        let until = Instant::now() + Duration::from_secs(5);
        s.input
            .as_mut()
            .unwrap()
            .write_all(handshake_tag(hide_secondary))?;
        let mut hdr = [0; 2];
        read_by(&mut reader, &mut hdr, until)?;
        if hdr[0] != b'R' || !(1..=MAX_TRAYS).contains(&(hdr[1] as usize)) {
            return Err(problem("invalid watchdog READY"));
        }
        for _ in 0..hdr[1] {
            let mut b = [0; 8];
            read_by(&mut reader, &mut b, until)?;
            let hw = i64::from_le_bytes(b) as isize;
            let mut b = [0; 4];
            read_by(&mut reader, &mut b, until)?;
            let owner = u32::from_le_bytes(b);
            let t = Tray { hw, owner };
            if !t.is_live() || (!hide_secondary && !t.is_primary()) {
                return Err(problem("Explorer changed before hide"));
            }
            s.backup.push(t);
        }
        if !valid_ready(hide_secondary, s.backup.iter().map(Tray::is_primary)) {
            return Err(problem("watchdog omitted primary taskbar"));
        }
        if !s.topology.unchanged()? {
            return Err(problem("display topology changed during watchdog setup"));
        }
        s.go = true;
        s.input.as_mut().unwrap().write_all(b"H")?;
        let mut ack = [0];
        read_by(&mut reader, &mut ack, until)?;
        if ack != *b"A" {
            return Err(problem("watchdog failed to arm"));
        }
        if !s.topology.unchanged()? {
            return Err(problem(
                "display topology changed while replacement was armed",
            ));
        }
        Ok(s)
    }
    pub fn healthy(&self) -> bool {
        (unsafe { WaitForSingleObject(self.child.as_raw_handle() as _, 0) == WAIT_TIMEOUT })
            && matches!(self.topology.unchanged(), Ok(true))
    }
    /// On normal shutdown, drop the appbar reservation first, then confirm
    /// restoration. On panic/early return Drop invokes the same bounded path.
    pub fn finish(mut self) -> io::Result<()> {
        self.close()
    }
    fn close(&mut self) -> io::Result<()> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        drop(self.input.take());
        // Closing the pipe plus signalling STOP also catches a guard that is
        // still between READY and ACTIVE when its parent encounters an error.
        if let Ok(e) = open_event(STOP, EVENT_MODIFY_STATE) {
            unsafe {
                SetEvent(e.0);
            }
        }
        let until = Instant::now() + Duration::from_secs(2);
        let exited = loop {
            match self.child.try_wait() {
                Ok(Some(st)) if st.success() => return Ok(()),
                Ok(Some(_)) => break true,
                Err(_) => break false,
                Ok(None) if Instant::now() >= until => break false,
                _ => thread::sleep(Duration::from_millis(15)),
            }
        };
        if self.go {
            restore_windows(&self.backup)?;
        }
        if !exited {
            return Err(problem("watchdog has not confirmed exit; retry --restore and restart Explorer via Task Manager if necessary"));
        }
        Ok(())
    }
}
impl Drop for Replacement {
    fn drop(&mut self) {
        if let Err(e) = self.close() {
            // Avoid eprintln!'s potential secondary panic in an unwinding Drop.
            let _=writeln!(io::stderr().lock(),"Taskbar restoration not confirmed: {e}. Run lite-shell --restore; if needed, restart Windows Explorer in Task Manager.");
        }
    }
}
/// With a running guard, restore only windows it owned. Without an instance,
/// this explicit last resort shows the genuine current Explorer tray windows.
pub fn emergency_restore() -> io::Result<()> {
    let ack = open_event(ACK, SYNC);
    match open_event(STOP, EVENT_MODIFY_STATE) {
        Ok(stop) => {
            win(unsafe { SetEvent(stop.0) })?;
            // ACK proves that the taskbar visibility was restored, but not
            // that the application's own AppBar reservation has been removed.
            // Wait for both owners to release the instance *without* retaining
            // the mutex handle ourselves. A modal/hung UI cannot report success.
            let until = Instant::now() + Duration::from_secs(4);
            let name = wide(SINGLE);
            loop {
                match Kernel::new(unsafe { OpenMutexW(SYNC, 0, name.as_ptr()) }) {
                    Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => break,
                    Err(e) => return Err(e),
                    Ok(m) => drop(m),
                }
                if Instant::now() >= until {
                    return Err(problem("Requested restore but lite-shell has not exited. Close its open dialogs; if unresponsive, end lite-shell (not its guard) in Task Manager and retry --restore."));
                }
                thread::sleep(Duration::from_millis(25));
            }
            if let Ok(ack) = ack {
                if unsafe { WaitForSingleObject(ack.0, 0) } != WAIT_OBJECT_0 {
                    return Err(problem("Instance closed; exact taskbar restoration was not confirmed. Inspect the taskbar; retry --restore if it is still hidden."));
                }
            }
            return Ok(());
        }
        Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => {}
        Err(e) => return Err(e),
    }
    // Prevent a concurrent new replacement from racing this last-resort repair.
    let _repair_lease = Instance::acquire()?;
    let all = trays(false, true);
    if all.is_empty() {
        return Err(problem(
            "no Explorer taskbar; restart Windows Explorer from Task Manager",
        ));
    }
    restore_windows(&all)
}

/// A top/bottom reservation attached to a live, process-owned top-level window. This is
/// an AppBar reservation, not a persistent SPI_SETWORKAREA setting. Explorer
/// owns the calculation incl. other appbars: never overwrite a prior work area.
pub struct AppBar {
    hw: HWND,
    height: i32,
    callback: u32,
    bottom: bool,
    registered: bool,
    last: std::cell::Cell<Option<(i32, i32, i32, i32)>>,
    reserved: std::cell::Cell<Option<(i32, i32, i32, i32)>>,
}
impl AppBar {
    fn data(&self) -> APPBARDATA {
        let mut d: APPBARDATA = unsafe { zeroed() };
        d.cbSize = size_of::<APPBARDATA>() as u32;
        d.hWnd = self.hw;
        d.uCallbackMessage = self.callback;
        d.uEdge = if self.bottom { ABE_BOTTOM } else { ABE_TOP };
        d
    }
    pub fn register_top(hwnd: isize, height: i32, callback_msg: u32) -> io::Result<Self> {
        Self::register(hwnd, height, callback_msg, false)
    }
    pub fn register(hwnd: isize, height: i32, callback_msg: u32, bottom: bool) -> io::Result<Self> {
        let hw = hwnd as HWND;
        if hw.is_null()
            || unsafe { IsWindow(hw) } == 0
            || pid(hw) != std::process::id()
            || !(1..=256).contains(&height)
            || !(WM_APP..=0xbfff).contains(&callback_msg)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid appbar registration",
            ));
        }
        let mut a = Self {
            hw,
            height,
            callback: callback_msg,
            bottom,
            registered: false,
            last: std::cell::Cell::new(None),
            reserved: std::cell::Cell::new(None),
        };
        let mut d = a.data();
        if unsafe { SHAppBarMessage(ABM_NEW, &mut d) } == 0 {
            return Err(problem("Explorer rejected appbar registration"));
        }
        a.registered = true;
        a.reposition()?;
        Ok(a)
    }
    /// Actual rectangle returned by Explorer on ABM_SETPOS. The caller can
    /// register a hidden reservation HWND and independently position its
    /// visible floating dock inside these bounds. No work-area SPI writes.
    pub fn bounds(&self) -> Option<(i32, i32, i32, i32)> {
        self.reserved.get()
    }
    pub fn reposition(&self) -> io::Result<()> {
        let mut d = self.data();
        let (width, screen_height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let (left, top, right, bottom) =
            initial_bounds(width, screen_height, self.height, self.bottom)
                .ok_or_else(|| problem("primary monitor missing or too small"))?;
        d.rc = RECT {
            left,
            top,
            right,
            bottom,
        };
        if unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut d) } == 0 {
            return Err(problem("Explorer failed to negotiate appbar"));
        }
        // Preserve Explorer's chosen edge. Enforce only the desired thickness.
        let r = d.rc;
        let (left, top, right, bottom) = negotiated_bounds(
            (r.left, r.top, r.right, r.bottom),
            width,
            screen_height,
            self.height,
            self.bottom,
        )
        .ok_or_else(|| problem("insufficient work area for appbar"))?;
        d.rc = RECT {
            left,
            top,
            right,
            bottom,
        };
        let r = d.rc;
        let desired = (r.left, r.top, r.right, r.bottom);
        if self.last.get() != Some(desired) {
            self.last.set(Some(desired)); // Suppress recursive ABN_POSCHANGED.
            if unsafe { SHAppBarMessage(ABM_SETPOS, &mut d) } == 0 {
                self.last.set(None);
                self.reserved.set(None);
                return Err(problem("Explorer failed to reserve appbar area"));
            }
            let r = d.rc;
            if r.left < 0
                || r.right > width
                || r.left >= r.right
                || r.top < 0
                || r.bottom > screen_height
                || r.top >= r.bottom
            {
                self.reserved.set(None);
                return Err(problem("Explorer returned invalid reservation bounds"));
            }
            self.reserved.set(Some((r.left, r.top, r.right, r.bottom)));
        }
        let (left, top, right, bottom) = self
            .bounds()
            .ok_or_else(|| problem("missing reservation bounds"))?;
        let r = RECT {
            left,
            top,
            right,
            bottom,
        };
        let mut at: RECT = unsafe { zeroed() };
        if unsafe { GetWindowRect(self.hw, &mut at) } != 0
            && (at.left, at.top, at.right, at.bottom) == (r.left, r.top, r.right, r.bottom)
        {
            return Ok(());
        }
        win(unsafe {
            SetWindowPos(
                self.hw,
                HWND_TOPMOST,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE,
            )
        })
    }
}
impl Drop for AppBar {
    fn drop(&mut self) {
        if self.registered {
            let mut d = self.data();
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut d);
            }
        }
    }
}
