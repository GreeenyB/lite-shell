//! Recovery-only transaction for the primary work area. No persisted SPI
//! profile flag, no registry/config change, no auto-application at startup.
//! Child guard owns the journal handle and is the normal SPI setter.
//! https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-systemparametersinfow
use super::*;
use crate::{
    edges::Bounds,
    workarea::{plan, restore_decision, Plan, RestoreDecision},
};
use std::{
    fs::File,
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::{
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SE_FILE_OBJECT,
        },
        *,
    },
    Storage::FileSystem::*,
    System::{Com::CoTaskMemFree, StationsAndDesktops::*},
    UI::Shell::{FOLDERID_LocalAppData, GetScaleFactorForMonitor, SHGetKnownFolderPath},
};

const LIMIT: usize = 4096;
// Keep the existing v0.7 record namespace and format. The encoded height
// field now explicitly admits zero; old positive records decode to the
// identical owned rectangle and cannot be silently ignored.
const MAGIC: &[u8; 8] = b"LTSWA07\0";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    sid: String,
    auth: u64,
    session: u32,
}
struct LocalAlloc(*mut c_void);
impl Drop for LocalAlloc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0 as _);
            }
        }
    }
}
fn wide_z_string(ptr: *const u16, cap: usize) -> io::Result<String> {
    if ptr.is_null() {
        return Err(problem("null Windows string"));
    }
    let mut n = 0;
    while n < cap {
        // Pointer is owned by a documented Windows string-producing API;
        // a hard cap prevents scanning corrupt/oversized results indefinitely.
        if unsafe { *ptr.add(n) } == 0 {
            return String::from_utf16(unsafe { std::slice::from_raw_parts(ptr, n) })
                .map_err(|_| problem("invalid Windows string"));
        }
        n += 1;
    }
    Err(problem("oversized Windows string"))
}
fn sid_text(sid: PSID) -> io::Result<String> {
    if sid.is_null() {
        return Err(problem("missing security SID"));
    }
    let mut p = null_mut::<u16>();
    win(unsafe { ConvertSidToStringSidW(sid, &mut p) })?;
    let _free = LocalAlloc(p as _);
    wide_z_string(p, 256)
}
fn object_name(h: HANDLE) -> io::Result<String> {
    if h.is_null() {
        return Err(problem("missing interactive Windows object"));
    }
    let mut buf = [0u16; 128];
    let mut needed = 0;
    win(unsafe {
        GetUserObjectInformationW(
            h,
            UOI_NAME,
            buf.as_mut_ptr() as *mut c_void,
            size_of::<[u16; 128]>() as u32,
            &mut needed,
        )
    })?;
    let n = buf
        .iter()
        .position(|c| *c == 0)
        .ok_or_else(|| problem("invalid desktop identity"))?;
    String::from_utf16(&buf[..n]).map_err(|_| problem("invalid desktop name"))
}
impl Scope {
    fn current() -> io::Result<Self> {
        // Never alter work area on a noninteractive/custom/secure desktop.
        if !object_name(unsafe { GetProcessWindowStation() })?.eq_ignore_ascii_case("WinSta0")
            || !object_name(unsafe { GetThreadDesktop(GetCurrentThreadId()) })?
                .eq_ignore_ascii_case("Default")
        {
            return Err(problem(
                "replacement/recovery requires the default interactive Windows desktop",
            ));
        }
        let mut token = null_mut();
        win(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
        let token = Kernel::new(token)?;
        let mut stats: TOKEN_STATISTICS = unsafe { zeroed() };
        let mut returned = 0;
        win(unsafe {
            GetTokenInformation(
                token.0,
                TokenStatistics,
                &mut stats as *mut _ as *mut c_void,
                size_of::<TOKEN_STATISTICS>() as u32,
                &mut returned,
            )
        })?;
        let auth = (u64::from(stats.AuthenticationId.HighPart as u32) << 32)
            | u64::from(stats.AuthenticationId.LowPart);
        let mut session = 0u32;
        win(unsafe {
            GetTokenInformation(
                token.0,
                TokenSessionId,
                &mut session as *mut _ as *mut c_void,
                4,
                &mut returned,
            )
        })?;
        if session == 0 {
            return Err(problem("session zero is not an interactive desktop"));
        }
        returned = 0;
        // TOKEN_USER includes a pointer to SID storage in the returned buffer.
        unsafe {
            GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut returned);
        }
        if returned < size_of::<TOKEN_USER>() as u32 || returned > 4096 {
            return Err(problem("invalid token user size"));
        }
        let mut user = vec![0usize; (returned as usize).div_ceil(size_of::<usize>())];
        win(unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                user.as_mut_ptr() as *mut c_void,
                returned,
                &mut returned,
            )
        })?;
        let tu = unsafe { &*(user.as_ptr() as *const TOKEN_USER) };
        let sid = sid_text(tu.User.Sid)?;
        if !sid.starts_with("S-1-") || !sid[4..].chars().all(|c| c.is_ascii_digit() || c == '-') {
            return Err(problem("unexpected token SID"));
        }
        Ok(Self { sid, auth, session })
    }
    fn path(&self) -> io::Result<PathBuf> {
        // Known Folder from OS, not environment or caller-provided pathname.
        // KF_FLAG_DONT_VERIFY avoids trying to verify a redirected/network path
        // before we have validated that it belongs to a local fixed drive.
        let mut p = null_mut::<u16>();
        if unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0x4000, null_mut(), &mut p) } < 0
            || p.is_null()
        {
            return Err(problem("local application data unavailable"));
        }
        struct Free(*mut u16);
        impl Drop for Free {
            fn drop(&mut self) {
                unsafe {
                    CoTaskMemFree(self.0 as _);
                }
            }
        }
        let _free = Free(p);
        // Windows paths can contain non-BMP characters; decoded UTF-16 is
        // still exact Unicode. Reject invalid surrogate rather than normalize.
        let dir = PathBuf::from(wide_z_string(p, 32768)?);
        let mut parts = dir.components();
        let drive = match parts.next() {
            Some(Component::Prefix(x)) => match x.kind() {
                Prefix::Disk(d) => d,
                _ => return Err(problem("journal directory is not local")),
            },
            _ => return Err(problem("journal directory is not absolute")),
        };
        if parts.next() != Some(Component::RootDir) {
            return Err(problem("journal directory has no local root"));
        }
        let root = [drive.to_ascii_uppercase() as u16, 58, 92, 0];
        if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
            return Err(problem("journal requires a fixed local drive"));
        }
        let mut walk = PathBuf::from(format!("{}:\\", char::from(drive)));
        let root_md = std::fs::symlink_metadata(&walk)?;
        if !root_md.is_dir() || root_md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(problem("journal drive root is redirected"));
        }
        for part in parts {
            if !matches!(part, Component::Normal(_)) {
                return Err(problem("ambiguous recovery directory"));
            }
            walk.push(part);
            let md = std::fs::symlink_metadata(&walk)?;
            if !md.is_dir() || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(problem(
                    "journal directory is redirected or not a directory",
                ));
            }
        }
        Ok(dir.join(format!(
            "LiteShell-workarea-v07-{}-{:016x}.journal",
            self.session, self.auth
        )))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    hw: isize,
    pid: u32,
    created: u64,
}
impl Target {
    fn capture(t: Tray) -> io::Result<Self> {
        if !t.still_same()? || !t.is_primary() {
            return Err(problem("primary Explorer tray identity changed"));
        }
        let p = Kernel::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, t.owner) })?;
        let mut c: FILETIME = unsafe { zeroed() };
        let mut e = c;
        let mut k = c;
        let mut u = c;
        win(unsafe { GetProcessTimes(p.0, &mut c, &mut e, &mut k, &mut u) })?;
        let created = (u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime);
        if created == 0 {
            return Err(problem("unavailable Explorer process identity"));
        }
        Ok(Self {
            hw: t.hw,
            pid: t.owner,
            created,
        })
    }
    fn tray(&self) -> Tray {
        Tray {
            hw: self.hw,
            owner: self.pid,
        }
    }
    fn matches(&self) -> bool {
        Self::capture(self.tray()).is_ok_and(|now| now == *self)
    }
}

fn bounds(r: RECT) -> Bounds {
    (r.left, r.top, r.right, r.bottom)
}
fn rect((left, top, right, bottom): Bounds) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}
fn dpi_identity(t: Target) -> io::Result<(u32, i32)> {
    let dpi = unsafe { GetDpiForWindow(t.hw as HWND) };
    let mon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if dpi == 0 || mon.is_null() {
        return Err(problem("unavailable primary DPI identity"));
    }
    let mut scale = 0;
    if unsafe { GetScaleFactorForMonitor(mon, &mut scale) } < 0 || scale <= 0 {
        return Err(problem("unavailable primary display scale"));
    }
    Ok((dpi, scale))
}
fn primary_full(topology: &DisplayTopology) -> io::Result<Bounds> {
    topology
        .0
        .iter()
        .find(|m| m.primary)
        .map(|m| m.rect)
        .ok_or_else(|| problem("primary display unavailable"))
}
pub(super) fn current_work() -> io::Result<Bounds> {
    let mut r: RECT = unsafe { zeroed() };
    win(unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut _ as *mut c_void, 0) })?;
    let h = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if h.is_null() {
        return Err(problem("primary display not available"));
    }
    let mut info: MONITORINFO = unsafe { zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    win(unsafe { GetMonitorInfoW(h, &mut info) })?;
    let full = info.rcMonitor;
    if info.dwFlags & MONITORINFOF_PRIMARY == 0
        || bounds(info.rcWork) != bounds(r)
        || r.left < full.left
        || r.top < full.top
        || r.right > full.right
        || r.bottom > full.bottom
        || r.left >= r.right
        || r.top >= r.bottom
    {
        return Err(problem("primary work-area readback is not stable"));
    }
    Ok(bounds(r))
}
fn wait_work(expected: Bounds) -> io::Result<()> {
    let until = Instant::now() + Duration::from_millis(900);
    loop {
        if matches!(current_work(),Ok(x) if x==expected) {
            return Ok(());
        }
        if Instant::now() >= until {
            return Err(problem("exact physical primary work area not confirmed"));
        }
        thread::sleep(Duration::from_millis(20));
    }
}
fn set_work_once(target: Bounds) -> io::Result<()> {
    let mut r = rect(target);
    // Transient only. Do not broadcast synchronously while our parent is
    // awaiting the guard handshake; no SPIF_UPDATEINIFILE or registry write.
    win(unsafe { SystemParametersInfoW(SPI_SETWORKAREA, 0, &mut r as *mut _ as *mut c_void, 0) })?;
    wait_work(target)
}

/// Snapshot authenticated before mutation and serialized to the recovery file.
/// No journal field may itself choose an arbitrary handle, location, or rect:
/// scope, topology, Explorer target/process creation, and geometry recompute
/// must all pass before any restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Record {
    scope: Scope,
    topology: DisplayTopology,
    target: Target,
    dpi: (u32, i32),
    plan: Plan,
}
impl Record {
    pub(super) fn capture(
        t: Tray,
        topology: DisplayTopology,
        bottom: bool,
        height: i32,
    ) -> io::Result<Self> {
        let scope = Scope::current()?;
        let target = Target::capture(t)?;
        let dpi = dpi_identity(target)?;
        let original = current_work()?;
        let mut r: RECT = unsafe { zeroed() };
        win(unsafe { GetWindowRect(t.hw as HWND, &mut r) })?;
        let full = primary_full(&topology)?;
        let native = bounds(r);
        let geom=plan(full,original,native,bottom,height)
            .ok_or_else(||io::Error::other(format!("ambiguous native tray/work-area reservation: monitor {full:?}, work {original:?}, tray {native:?}; use --try")))?;
        let rec = Self {
            scope,
            topology,
            target,
            dpi,
            plan: geom,
        };
        rec.verify_before_hide()?;
        Ok(rec)
    }
    fn verify_scope(&self) -> io::Result<()> {
        if Scope::current()? != self.scope {
            return Err(problem(
                "recovery record belongs to another logon/session/desktop",
            ));
        }
        Ok(())
    }
    fn verify_identity(&self) -> io::Result<()> {
        self.verify_scope()?;
        if !self.topology.unchanged()?
            || !self.target.matches()
            || dpi_identity(self.target)? != self.dpi
        {
            return Err(problem(
                "original Explorer/monitor/DPI identity has changed; no work-area overwrite",
            ));
        }
        Ok(())
    }
    pub(super) fn strip(&self) -> Option<Bounds> {
        self.plan.strip
    }
    pub(super) fn placement_bounds(&self) -> Bounds {
        self.plan.placement_bounds()
    }
    pub(super) fn verify_before_hide(&self) -> io::Result<()> {
        self.verify_identity()?;
        let mut r: RECT = unsafe { zeroed() };
        win(unsafe { GetWindowRect(self.target.hw as HWND, &mut r) })?;
        if !matches!(current_work(),Ok(x) if x==self.plan.original)
            || bounds(r) != self.plan.tray
            || unsafe { IsWindowVisible(self.target.hw as HWND) } == 0
        {
            return Err(problem("original tray/work area changed before hide"));
        }
        Ok(())
    }
    pub(super) fn agrees(
        &self,
        t: Tray,
        topology: &DisplayTopology,
        bottom: bool,
        height: i32,
    ) -> bool {
        self.target.hw == t.hw
            && self.target.pid == t.owner
            && self.topology == *topology
            && self.plan.bottom == bottom
            && self.plan.height == height
    }
    pub(super) fn apply(&self) -> io::Result<()> {
        self.verify_identity()?;
        if unsafe { IsWindowVisible(self.target.hw as HWND) } != 0 {
            return Err(problem("Explorer tray reappeared before work-area change"));
        }
        let now = current_work()?;
        // Explorer may remove its own verified margin while hiding the tray.
        // Accept only the exact initial work area or the computed base.
        if now != self.plan.original && now != self.plan.base {
            return Err(problem("work area changed unexpectedly while hiding tray"));
        }
        if now != self.plan.owned {
            set_work_once(self.plan.owned)?;
        }
        self.verify_identity()?;
        wait_work(self.plan.owned)
    }
    pub(super) fn healthy(&self) -> bool {
        matches!(self.topology.unchanged(), Ok(true))
            && self.target.matches()
            && matches!(dpi_identity(self.target),Ok(x) if x==self.dpi)
            && matches!(current_work(),Ok(x) if x==self.plan.owned)
    }
    fn restore_owned_once(&self) -> io::Result<()> {
        self.verify_identity()?;
        let current = current_work()?;
        if !self.target.matches() {
            return Err(problem("Explorer changed before exact work-area restore"));
        }
        let hidden = unsafe { IsWindowVisible(self.target.hw as HWND) } == 0;
        match restore_decision(&self.plan, Some(current), true, hidden) {
            RestoreDecision::AlreadyOriginal | RestoreDecision::TrayOnly => Ok(()),
            RestoreDecision::WriteOriginal => set_work_once(self.plan.original),
            RestoreDecision::PreserveUnknown => {
                Err(problem("work area changed before restore; preserved it"))
            }
        }
    }
    fn restore(&self) -> io::Result<()> {
        self.verify_scope()?;
        let original_live = self.target.matches();
        // Never restore stale physical coordinates after monitor or Explorer
        // change, even if a new work area accidentally equals our old value.
        let mut issue = None;
        if !original_live
            || !matches!(self.topology.unchanged(), Ok(true))
            || !matches!(dpi_identity(self.target),Ok(x) if x==self.dpi)
        {
            issue = Some(problem(
                "original Explorer/monitor/DPI changed; work area left untouched",
            ));
        } else {
            let hidden =
                self.target.matches() && unsafe { IsWindowVisible(self.target.hw as HWND) } == 0;
            match restore_decision(&self.plan,current_work().ok(),true,hidden){
                RestoreDecision::AlreadyOriginal=>{},
                RestoreDecision::WriteOriginal=>{
                    // Compare-own before one restore write. If readback
                    // differs due DPI or an external race, report unknown
                    // state without repeatedly writing guessed coordinates.
                    if let Err(e)=self.restore_owned_once(){issue=Some(e)}
                },
                RestoreDecision::TrayOnly=>{
                    // May have been interrupted after hide before setter.
                    // Let original tray visibility restore its own margin.
                },
                RestoreDecision::PreserveUnknown=>issue=Some(problem("work area externally changed or unreadable; preserved it instead of overwriting")),
            }
        }
        if original_live {
            if let Err(e) = restore_windows(&[self.target.tray()]) {
                if issue.is_none() {
                    issue = Some(e);
                }
            }
        }
        if let Some(e) = issue {
            return Err(e);
        }
        self.verify_identity()?;
        wait_work(self.plan.original)?;
        if unsafe { IsWindowVisible(self.target.hw as HWND) } == 0 {
            return Err(problem("original tray visibility did not restore"));
        }
        Ok(())
    }
    fn encode(&self) -> io::Result<Vec<u8>> {
        let mut b = Vec::new();
        b.extend(MAGIC);
        b.extend(self.scope.auth.to_le_bytes());
        b.extend(self.scope.session.to_le_bytes());
        let sid = self.scope.sid.as_bytes();
        b.extend((sid.len() as u16).to_le_bytes());
        b.extend(sid);
        b.push(self.topology.0.len() as u8);
        for m in &self.topology.0 {
            b.push(m.device.len() as u8);
            for c in &m.device {
                b.extend(c.to_le_bytes())
            }
            write_rect(&mut b, m.rect);
            b.push(u8::from(m.primary));
        }
        b.extend((self.target.hw as i64).to_le_bytes());
        b.extend(self.target.pid.to_le_bytes());
        b.extend(self.target.created.to_le_bytes());
        b.extend(self.dpi.0.to_le_bytes());
        b.extend(self.dpi.1.to_le_bytes());
        write_rect(&mut b, self.plan.full);
        write_rect(&mut b, self.plan.original);
        write_rect(&mut b, self.plan.tray);
        b.push(u8::from(self.plan.bottom));
        b.extend(self.plan.height.to_le_bytes());
        if b.len() > LIMIT {
            return Err(problem("monitor recovery record exceeds 4 KiB"));
        }
        Ok(b)
    }
    fn decode(bytes: &[u8], scope: &Scope) -> io::Result<Self> {
        if bytes.len() > LIMIT {
            return Err(problem("oversize recovery journal"));
        }
        let mut c = Cursor {
            data: bytes,
            pos: 0,
        };
        if c.take(8)? != MAGIC {
            return Err(problem("invalid recovery journal magic"));
        }
        let auth = c.u64()?;
        let session = c.u32()?;
        let sid_len = c.u16()? as usize;
        if sid_len > 256 {
            return Err(problem("bad recovery SID length"));
        }
        let sid =
            std::str::from_utf8(c.take(sid_len)?).map_err(|_| problem("invalid recovery SID"))?;
        if auth != scope.auth || session != scope.session || sid != scope.sid {
            return Err(problem("recovery scope mismatch"));
        }
        let count = c.u8()? as usize;
        if count == 0 || count > MAX_MONITORS {
            return Err(problem("bad recovery monitor count"));
        }
        let mut monitors = Vec::with_capacity(count);
        for _ in 0..count {
            let n = c.u8()? as usize;
            if n == 0 || n > 32 {
                return Err(problem("bad monitor device length"));
            }
            let mut device = Vec::with_capacity(n);
            for _ in 0..n {
                device.push(c.u16()?);
            }
            if device.contains(&0) {
                return Err(problem("bad monitor device"));
            }
            monitors.push(Monitor {
                device,
                rect: c.rect()?,
                primary: c.boolean()?,
            });
        }
        let topology = DisplayTopology(
            canonical(monitors).ok_or_else(|| problem("invalid recovery topology"))?,
        );
        let hw = isize::try_from(c.u64()? as i64).map_err(|_| problem("invalid recovery HWND"))?;
        let pid = c.u32()?;
        let created = c.u64()?;
        if hw == 0 || pid == 0 || created == 0 {
            return Err(problem("invalid recovery Explorer identity"));
        }
        let dpi = (c.u32()?, c.i32()?);
        if dpi.0 == 0 || dpi.1 <= 0 {
            return Err(problem("invalid recovery DPI identity"));
        }
        let full = c.rect()?;
        let original = c.rect()?;
        let tray = c.rect()?;
        let bottom = c.boolean()?;
        let height = c.i32()?;
        if c.pos != bytes.len() || full != primary_full(&topology)? {
            return Err(problem("inconsistent recovery geometry"));
        }
        let plan = plan(full, original, tray, bottom, height)
            .ok_or_else(|| problem("unproven recovery reservation geometry"))?;
        Ok(Self {
            scope: scope.clone(),
            topology,
            target: Target { hw, pid, created },
            dpi,
            plan,
        })
    }
}
fn write_rect(buf: &mut Vec<u8>, r: Bounds) {
    for v in [r.0, r.1, r.2, r.3] {
        buf.extend(v.to_le_bytes());
    }
}
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| problem("journal size overflow"))?;
        let b = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| problem("truncated recovery journal"))?;
        self.pos = end;
        Ok(b)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn boolean(&mut self) -> io::Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(problem("invalid journal boolean")),
        }
    }
    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> io::Result<i32> {
        Ok(self.u32()? as i32)
    }
    fn rect(&mut self) -> io::Result<Bounds> {
        Ok((self.i32()?, self.i32()?, self.i32()?, self.i32()?))
    }
}
fn checked_file(file: &File, scope: &Scope) -> io::Result<()> {
    let md = file.metadata()?;
    if !md.is_file()
        || md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || md.len() > LIMIT as u64
    {
        return Err(problem("recovery journal is not a bounded ordinary file"));
    }
    let h = file.as_raw_handle() as HANDLE;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    win(unsafe { GetFileInformationByHandle(h, &mut info) })?;
    if info.nNumberOfLinks != 1 {
        return Err(problem(
            "recovery journal must not have alternate hard links",
        ));
    }
    let mut owner: PSID = null_mut();
    let mut acl: *mut ACL = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    let result = unsafe {
        GetSecurityInfo(
            h,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd,
        )
    };
    let _free = LocalAlloc(sd as _);
    if result != 0 || owner.is_null() || acl.is_null() {
        return Err(problem("cannot authenticate recovery ACL"));
    }
    if sid_text(owner)? != scope.sid {
        return Err(problem("recovery journal owner mismatch"));
    }
    let mut ctrl: SECURITY_DESCRIPTOR_CONTROL = 0;
    let mut rev = 0;
    win(unsafe { GetSecurityDescriptorControl(sd, &mut ctrl, &mut rev) })?;
    if ctrl & SE_DACL_PROTECTED == 0 {
        return Err(problem("recovery journal DACL is not protected"));
    }
    let mut ai: ACL_SIZE_INFORMATION = unsafe { zeroed() };
    win(unsafe {
        GetAclInformation(
            acl,
            &mut ai as *mut _ as *mut c_void,
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    })?;
    if ai.AceCount != 2 {
        return Err(problem("unexpected recovery ACL entries"));
    }
    let mut user = false;
    let mut system = false;
    for i in 0..ai.AceCount {
        let mut ace = null_mut();
        win(unsafe { GetAce(acl, i, &mut ace) })?;
        if ace.is_null() {
            return Err(problem("missing recovery ACL entry"));
        }
        let hdr = unsafe { &*(ace as *const ACE_HEADER) };
        // ACCESS_ALLOWED_ACE_TYPE = 0 (ACE_HEADER in WinNT).
        if hdr.AceType != 0
            || hdr.AceFlags != 0
            || usize::from(hdr.AceSize) < size_of::<ACCESS_ALLOWED_ACE>()
        {
            return Err(problem("unexpected recovery ACL type"));
        }
        let a = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        let who = sid_text(&a.SidStart as *const u32 as PSID)?;
        if who == scope.sid && !user {
            user = true
        } else if who == "S-1-5-18" && !system {
            system = true
        } else {
            return Err(problem("untrusted recovery ACL principal"));
        }
    }
    if !user || !system {
        return Err(problem("incomplete private recovery ACL"));
    }
    Ok(())
}
fn open_record(path: &Path, scope: &Scope, exclusive: bool) -> io::Result<File> {
    // FILE_FLAG_OPEN_REPARSE_POINT rejects a substituted final symlink rather
    // than following it; checked_file additionally rejects hard-link aliases.
    let p: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let access = GENERIC_READ | READ_CONTROL | if exclusive { DELETE } else { 0 };
    let share = if exclusive {
        FILE_SHARE_READ
    } else {
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
    };
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            access,
            share,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let f = unsafe { File::from_raw_handle(h as _) };
    checked_file(&f, scope)?;
    Ok(f)
}
fn decode_file(f: &mut File, scope: &Scope) -> io::Result<Record> {
    let mut b = Vec::new();
    f.take((LIMIT + 1) as u64).read_to_end(&mut b)?;
    Record::decode(&b, scope)
}
fn remove_handle(f: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    win(unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle() as _,
            FileDispositionInfo,
            &disposition as *const _ as *const c_void,
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    })
}

pub(super) struct Journal {
    file: File,
    pub(super) record: Record,
}
impl Journal {
    pub(super) fn create(record: Record) -> io::Result<Self> {
        let path = record.scope.path()?;
        let bytes = record.encode()?;
        // Private protected ACL: explicit owner current account, exactly
        // current user + LocalSystem allowed. No inherited/world ACEs.
        let descriptor = wide(&format!(
            "O:{}D:P(A;;FA;;;SY)(A;;FA;;;{})",
            record.scope.sid, record.scope.sid
        ));
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        win(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                descriptor.as_ptr(),
                1,
                &mut sd,
                null_mut(),
            )
        })?;
        let _free = LocalAlloc(sd as _);
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let p: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let h = unsafe {
            CreateFileW(
                p.as_ptr(),
                GENERIC_READ | GENERIC_WRITE | READ_CONTROL | DELETE,
                FILE_SHARE_READ,
                &sa,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            let e = io::Error::last_os_error();
            return Err(if e.kind() == io::ErrorKind::AlreadyExists {
                problem("recovery journal already exists; use --restore before replacing")
            } else {
                e
            });
        }
        let mut file = unsafe { File::from_raw_handle(h as _) };
        // No mutation may occur until exact bounded record is durably
        // written and the parent verifies it through its private handshake.
        if let Err(e) = checked_file(&file, &record.scope)
            .and_then(|_| file.write_all(&bytes))
            .and_then(|_| file.sync_all())
        {
            let _ = remove_handle(&file);
            return Err(e);
        }
        Ok(Self { file, record })
    }
    pub(super) fn parent_snapshot() -> io::Result<Record> {
        let scope = Scope::current()?;
        let mut f = open_record(&scope.path()?, &scope, false)?;
        decode_file(&mut f, &scope)
    }
    pub(super) fn discard_unapplied(self) -> io::Result<()> {
        // This is our exclusive create-new handle. No HWND or work-area
        // mutation was attempted, so no restoration is necessary.
        remove_handle(&self.file)
    }
    pub(super) fn restore(self) -> io::Result<()> {
        self.record.restore()?;
        remove_handle(&self.file).map_err(|e| {
            io::Error::other(format!(
                "work area restored; recovery journal could not be removed: {e}"
            ))
        })
    }
}
/// Called only when no guard can still write. Parent supplies its pre-GO
/// snapshot; explicit --restore after both processes die may use a verified
/// same-logon journal. Never trust a mismatching disk record over memory.
pub(super) fn ensure_scope() -> io::Result<()> {
    Scope::current().map(|_| ())
}

pub(super) fn recover(expected: Option<&Record>) -> io::Result<bool> {
    let scope = Scope::current()?;
    let path = scope.path()?;
    let mut file = match open_record(&path, &scope, true) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(r) = expected {
                r.restore()?;
                return Ok(true);
            }
            return Ok(false);
        }
        Err(e) => {
            if let Some(r) = expected {
                r.restore()?;
                return Err(io::Error::other(format!("restored from authenticated memory snapshot; journal unavailable or not trusted, left untouched: {e}")));
            }
            return Err(e);
        }
    };
    let record = match decode_file(&mut file, &scope) {
        Ok(r) => r,
        Err(e) => {
            if let Some(r) = expected {
                r.restore()?;
                return Err(io::Error::other(format!("restored from authenticated memory snapshot; invalid journal left untouched: {e}")));
            }
            return Err(e);
        }
    };
    if let Some(r) = expected {
        if *r != record {
            r.restore()?;
            return Err(problem(
                "restored from authenticated memory snapshot; mismatching journal left untouched",
            ));
        }
    }
    record.restore()?;
    remove_handle(&file).map_err(|e| {
        io::Error::other(format!(
            "work area restored; recovery journal could not be removed: {e}"
        ))
    })?;
    Ok(true)
}
