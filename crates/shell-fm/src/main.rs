#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
fn main() {
    let res = shell_fm::parse_cli(std::env::args_os().skip(1))
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))
        .and_then(|a| shell_fm::run(a.start, a.favorites, a.theme, a.glass));
    if let Err(e) = res {
        shell_fm::show_error(&e.to_string());
        // Preserve a distinct actionable result for an already-open session.
        std::process::exit(if e.kind() == std::io::ErrorKind::AlreadyExists {
            3
        } else {
            1
        });
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("lite-fm requires Windows.");
    std::process::exit(2);
}
