//! Test-only mock peer. Uses production parser, never system/Windows actions.
use shell_platform::guard_protocol::{self as p, Ready, Request};
use std::{
    io::{self, Read, Write},
    time::Duration,
};
fn run() -> io::Result<()> {
    let mode = std::env::args().nth(1).unwrap_or_default();
    // Coherent BufReader-style stream consumption is valid when not mixed
    // with kernel peeking. Production Windows transport uses raw sync handles.
    let mut r = io::stdin().lock();
    let mut w = io::stdout().lock();
    if mode == "early-exit" {
        return Err(io::Error::other("early fixture exit"));
    }
    let req = match Request::read_from(&mut r) {
        Ok(req) => req,
        Err(e) => {
            p::write_error(&mut w, &e)?;
            w.flush()?;
            return Err(e);
        }
    };
    eprintln!("REQUEST {} {}", req.bottom, req.height);
    if mode == "timeout" {
        std::thread::sleep(Duration::from_secs(5));
        return Err(io::Error::other("fixture delayed"));
    }
    if mode == "malformed-ready" {
        w.write_all(b"X")?;
        w.flush()?;
        return Err(io::Error::other("fixture malformed READY"));
    }
    w.write_all(
        &Ready {
            hwnd: 123,
            pid: 456,
        }
        .encode(),
    )?;
    w.flush()?;
    p::read_go(&mut r)?;
    eprintln!("MOCK_ENTERED");
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            eprintln!("MOCK_RESTORED");
        }
    }
    let _cleanup = Cleanup;
    if mode == "lost-active" {
        return Err(io::Error::other("fixture lost acknowledgement"));
    }
    w.write_all(b"A")?;
    w.flush()?;
    let mut b = [0];
    let _ = r.read(&mut b)?; // wait for peer EOF or stop
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(7)
    }
}
