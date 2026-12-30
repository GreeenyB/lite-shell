#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
fn main() {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().map(std::path::PathBuf::from);
    let res = if args.next().is_some() {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Usage: lite-fm.exe [local-directory]",
        ))
    } else {
        shell_fm::run(path)
    };
    if let Err(e) = res {
        shell_fm::show_error(&e.to_string());
        std::process::exit(1);
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("lite-fm requires Windows.");
    std::process::exit(2);
}
