//! Windows desktop overlay/temporary replacement. No registry or installation step.
#![forbid(unsafe_code)]
use shell_core::{parse_cli, Cli, Mode};
use std::{error::Error, process::ExitCode};
const HELP:&str="lite-shell 0.8.1\n  --try                overlay; native taskbar stays visible (default)\n  --replace-bar        temporary primary tray replacement; guarded work area\n  --restore            restore the running session or perform safe recovery\n  --fm [LOCAL_PATH]    open the separate file browser\n  --config <PATH>      strict local TOML; never enables replacement\n  --check-config <PATH>  validate local TOML, no GUI\n  --print-default-config write default TOML to stdout, no GUI\n  --help | --version\nExit using the bar's Exit button or Ctrl+C in its console.";
fn main() -> ExitCode {
    match parse_cli(std::env::args_os().skip(1))
        .map_err(Box::<dyn Error>::from)
        .and_then(entry)
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lite-shell: {e}");
            ExitCode::FAILURE
        }
    }
}
fn entry(c: Cli) -> std::result::Result<(), Box<dyn Error>> {
    match c.mode {
        Mode::Help => {
            println!("{HELP}");
            return Ok(());
        }
        Mode::Version => {
            println!("lite-shell {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Mode::PrintDefaultConfig => {
            print!("{}", shell_core::DEFAULT_CONFIG_TOML);
            return Ok(());
        }
        Mode::CheckConfig(path) => {
            read_config(&path)?;
            println!("Config OK (syntax and schema; no GUI or application launch)");
            return Ok(());
        }
        _ => {}
    }
    #[cfg(windows)]
    {
        native(c)
    }
    #[cfg(not(windows))]
    {
        Err(
            "Windows 10/11 required for GUI and recovery; this host supports configuration checks and portable tests"
                .into(),
        )
    }
}
#[cfg(any(windows, test))]
fn ordinary_component(name: &std::ffi::OsStr) -> bool {
    let n = name.to_string_lossy();
    if n.is_empty()
        || n.ends_with(['.', ' '])
        || n.chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
    {
        return false;
    }
    let base = n
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) && !["LPT", "COM"].iter().any(|p| {
        base.strip_prefix(p).is_some_and(|d| {
            matches!(
                d,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
#[cfg(windows)]
fn read_config(path: &std::path::Path) -> std::result::Result<shell_core::Config, Box<dyn Error>> {
    use std::{
        io::Read,
        os::windows::fs::MetadataExt,
        path::{Component, Prefix},
    };
    // Do not canonicalize untrusted paths before checking local drive and each component.
    if path.as_os_str().is_empty() {
        return Err("empty path".into());
    }
    for part in path.components() {
        if matches!(part, Component::ParentDir) {
            return Err("config: explicit '..' not supported".into());
        }
        if let Component::Normal(name) = part {
            if !ordinary_component(name) {
                return Err("config: not an ordinary file name".into());
            }
        }
    }
    let abs = std::path::absolute(path)?;
    let mut parts = abs.components();
    let drive = match parts.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) => d,
            _ => return Err("Only local drive-letter config paths are supported".into()),
        },
        _ => return Err("local config required".into()),
    };
    if !shell_platform::is_local_drive_letter(drive) {
        return Err("config must be on a local drive".into());
    }
    let mut head = std::path::PathBuf::new();
    for part in abs.components() {
        head.push(part);
        match part {
            Component::ParentDir => return Err("use a config path without '..'".into()),
            Component::Normal(name) => {
                if !ordinary_component(name) {
                    return Err("config: invalid path component".into());
                }
                let m = std::fs::symlink_metadata(&head)?;
                if m.file_attributes() & 0x400 != 0 {
                    return Err("config through reparse points is not supported".into());
                }
            }
            _ => {}
        }
    }
    if !abs.is_file() {
        return Err("config must be a regular local file".into());
    }
    let mut s = String::new();
    std::fs::File::open(abs)?
        .take((shell_core::CONFIG_CAP + 1) as u64)
        .read_to_string(&mut s)?;
    Ok(shell_core::Config::parse(&s)?)
}
// Portable read-only parser CLI for host-side validation. Do not follow links or read
// devices. The Windows variant above also checks Windows local-drive and path rules.
#[cfg(not(windows))]
fn read_config(path: &std::path::Path) -> std::result::Result<shell_core::Config, Box<dyn Error>> {
    use std::{fs, io::Read, path::Component};
    if path.as_os_str().is_empty() {
        return Err("empty path".into());
    }
    let abs = std::path::absolute(path)?;
    let mut head = std::path::PathBuf::new();
    for part in abs.components() {
        if matches!(part, Component::ParentDir) {
            return Err("use a config path without '..'".into());
        }
        head.push(part);
        if fs::symlink_metadata(&head)?.file_type().is_symlink() {
            return Err("config through a symbolic link is not supported".into());
        }
    }
    if !fs::symlink_metadata(&abs)?.is_file() {
        return Err("config must be a regular file".into());
    }
    let f = fs::File::open(&abs)?;
    let mut content = String::new();
    f.take((shell_core::CONFIG_CAP + 1) as u64)
        .read_to_string(&mut content)?;
    Ok(shell_core::Config::parse(&content)?)
}
#[cfg(windows)]
fn native(c: Cli) -> std::result::Result<(), Box<dyn Error>> {
    match c.mode {
        Mode::Watchdog(pid) => return Ok(shell_platform::run_watchdog(pid)?),
        Mode::Restore => return Ok(shell_platform::emergency_restore()?),
        _ => {}
    }
    let cfg = match c.config {
        Some(path) => read_config(&path)?,
        None => shell_core::Config::default(),
    };
    match c.mode {
        Mode::Files(path) => {
            if !cfg.modules.fm || !cfg!(feature = "fm") {
                return Err("file browser disabled in config/build".into());
            }
            #[cfg(feature = "fm")]
            {
                use std::process::{Command, Stdio};
                let here = std::env::current_exe()?;
                let exe = here
                    .parent()
                    .ok_or("no parent directory")?
                    .join("lite-fm.exe");
                let mut cmd = Command::new(exe);
                cmd.arg("--theme")
                    .arg(if cfg.theme == shell_core::Theme::Light {
                        "light"
                    } else {
                        "dark"
                    });
                cmd.arg(if cfg.glass && cfg.theme != shell_core::Theme::Contrast {
                    "--glass"
                } else {
                    "--no-glass"
                });
                if let Some(p) = path {
                    cmd.arg(p);
                }
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()?;
                Ok(())
            }
            #[cfg(not(feature = "fm"))]
            {
                let _ = path;
                Err("file browser feature omitted".into())
            }
        }
        Mode::Try | Mode::Replace => {
            if matches!(c.mode, Mode::Replace) && cfg.hide_secondary {
                return Err("v0.7 replacement is primary-only; set hide_secondary=false. No taskbar or work-area change was made".into());
            }
            if !cfg.modules.bar || !cfg!(feature = "bar") {
                return Err("bar disabled; nothing changed".into());
            }
            #[cfg(feature = "bar")]
            {
                if cfg.status && !cfg!(feature = "status") {
                    return Err("status=true requires a build with --features status; set status=false or rebuild".into());
                }
                if cfg.bluetooth && !cfg!(feature = "bluetooth") {
                    return Err("bluetooth=true requires a build with --features bluetooth; set bluetooth=false or rebuild".into());
                }
                let replace = matches!(c.mode, Mode::Replace);
                if cfg.auto_hide && !replace {
                    eprintln!("auto_hide applies only to explicit --replace-bar; --try remains a visible overlay.");
                }

                let instance = match shell_platform::Instance::acquire() {
                    Ok(instance) => instance,
                    Err(e) => {
                        if e.kind() == std::io::ErrorKind::AlreadyExists {
                            shell_platform::notify_instance_busy();
                        }
                        return Err(e.into());
                    }
                };
                let _ctrl = shell_platform::install_ctrl_handler()?;
                shell_bar::run(
                    cfg.modules.fm && cfg!(feature = "fm"),
                    matches!(c.mode, Mode::Replace),
                    &instance,
                    cfg.theme,
                    cfg.hide_secondary,
                    cfg.edge,
                    &cfg.pins,
                    cfg.clock_format,
                    cfg.density,
                    cfg.quick_launch,
                    cfg.status,
                    cfg.glass && cfg.theme != shell_core::Theme::Contrast,
                    cfg.layout,
                    cfg.window_style,
                    cfg.accent,
                    cfg.auto_hide && replace,
                    cfg.animations,
                    cfg.bluetooth,
                )?;
                Ok(())
            }
            #[cfg(not(feature = "bar"))]
            {
                Err("no bar feature".into())
            }
        }
        _ => unreachable!(),
    }
}
#[cfg(test)]
mod config_paths {
    use super::*;
    #[test]
    fn no_devices_or_streams() {
        for s in [
            "CON.txt",
            "AUX",
            "aux .log",
            "COM¹.txt",
            "LPT9.doc",
            "a:stream",
            "a.txt.",
            "a ",
            r"a\b",
            "a|b",
        ] {
            assert!(!ordinary_component(s.as_ref()), "{s}");
        }
        for s in ["tệp.toml", "dev-kit.ini"] {
            assert!(ordinary_component(s.as_ref()))
        }
    }
}
