//! Explicit local pinned executable launch. No shell interpreter or PATH discovery.
use std::{
    ffi::OsStr,
    fs, io,
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Component, Path, PathBuf, Prefix},
    process::{Command, Stdio},
};
fn reject(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn ordinary(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    if name.is_empty()||name.ends_with(['.',' '])||name.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')||r#"<>:"/\|?*"#.contains(c)) {return false;}
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|p| {
        base.strip_prefix(p).is_some_and(|d| {
            matches!(
                d,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
/// Read-only validation before icon extraction or an explicit app launch.
pub fn verified_local_exe(path: &Path) -> io::Result<()> {
    // Do not normalize arbitrary input first; disallow aliases, junctions, alternate streams, UNC paths.
    let s = path
        .to_str()
        .ok_or_else(|| reject("Pin contains invalid UTF-16"))?;
    let root = s.as_bytes();
    if root.len() < 7
        || root.len() > 1024
        || !root[0].is_ascii_alphabetic()
        || root[1] != b':'
        || !matches!(root[2], b'\\' | b'/')
    {
        return Err(reject("Pin must be a full local drive-letter path"));
    }
    if !s[3..]
        .split(['\\', '/'])
        .all(|p| !matches!(p, "." | "..") && ordinary(p.as_ref()))
    {
        return Err(reject("Unsafe path component"));
    }
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|p| p.eq_ignore_ascii_case("exe"))
    {
        return Err(reject("Pin requires a local .exe"));
    }
    let drive = match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) => d,
            _ => return Err(reject("Unsupported path prefix")),
        },
        _ => return Err(reject("Missing drive")),
    };
    if !super::is_local_drive_letter(drive) {
        return Err(reject("Pin is on a disallowed drive"));
    }
    let mut head = PathBuf::new();
    for part in path.components() {
        head.push(part);
        if matches!(part, Component::Normal(_)) {
            let m = fs::symlink_metadata(&head)?;
            if m.file_attributes() & 0x400 != 0 {
                return Err(reject("Reparse point in pinned path"));
            }
        }
    }
    if !fs::metadata(path)?.is_file() {
        return Err(reject("Not a regular executable file"));
    }
    Ok(())
}
pub fn launch_pinned(path: &Path, args: &[String]) -> io::Result<()> {
    verified_local_exe(path)?;
    // Native args() supplies structured argument quoting. Reject known command/script hosts.
    let base = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if [
        "cmd.exe",
        "powershell.exe",
        "pwsh.exe",
        "wscript.exe",
        "cscript.exe",
        "mshta.exe",
        "rundll32.exe",
        "regsvr32.exe",
    ]
    .contains(&base.as_str())
    {
        return Err(reject(
            "Pin directly to an application, not a command/script host",
        ));
    }
    if args.len() > 16
        || args.iter().any(|a| a.contains('\0'))
        || args
            .iter()
            .map(|a| a.encode_utf16().count() + 1)
            .sum::<usize>()
            > 4096
    {
        return Err(reject("Pin arguments exceed limits"));
    }
    // Pin config is user-owned/trusted, not an execution sandbox. App-specific argument parsing and
    // same-user races are outside the boundary. The launcher does not expand shell syntax or run a script.
    // Set cwd to the verified executable directory and close all inherited stdin/out/err.
    Command::new(path)
        .args(args)
        .current_dir(path.parent().ok_or_else(|| reject("No parent directory"))?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW) // CREATE_NO_WINDOW for console apps; ignored by GUI subsystem
        .spawn()
        .map(|_| ())
}
