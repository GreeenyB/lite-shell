#![cfg(feature = "protocol-tests")]
use shell_platform::guard_protocol::{self as p, Ready, Request};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// Portable test adapter only: a reader thread with one coherent byte
// queue and a deadline. Production Windows uses raw sync Peek/ReadFile.
// Every test has a bounded read and reaps/kills ONLY its known mock child.
struct TimedReader {
    incoming: Receiver<io::Result<Vec<u8>>>,
    pending: VecDeque<u8>,
    until: Instant,
}
impl Read for TimedReader {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if b.is_empty() {
            return Ok(0);
        }
        while self.pending.is_empty() {
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "portable fixture read deadline",
                ));
            }
            match self.incoming.recv_timeout(left) {
                Ok(Ok(bytes)) => self.pending.extend(bytes),
                Ok(Err(e)) => return Err(e),
                Err(RecvTimeoutError::Disconnected) => return Ok(0),
                Err(RecvTimeoutError::Timeout) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "portable fixture read deadline",
                    ))
                }
            }
        }
        let n = b.len().min(self.pending.len());
        for x in &mut b[..n] {
            *x = self.pending.pop_front().expect("pending length checked");
        }
        Ok(n)
    }
}
struct Peer {
    child: Child,
    reader: TimedReader,
    worker: Option<JoinHandle<()>>,
    reaped: bool,
}
impl Peer {
    fn spawn(mode: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lite-shell-wire-fixture"))
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || loop {
            let mut b = [0; 128];
            match out.read(&mut b) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(Ok(b[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        });
        Self {
            child,
            reader: TimedReader {
                incoming: rx,
                pending: VecDeque::new(),
                until: Instant::now() + Duration::from_secs(3),
            },
            worker: Some(worker),
            reaped: false,
        }
    }
    fn send(&mut self, b: &[u8]) {
        self.child.stdin.as_mut().unwrap().write_all(b).unwrap();
    }
    fn read(&mut self, d: Duration) -> &mut TimedReader {
        self.reader.until = Instant::now() + d;
        &mut self.reader
    }
    fn ready(&mut self) -> io::Result<Ready> {
        Ready::read_from(self.read(Duration::from_secs(3)))
    }
    fn active(&mut self) -> io::Result<()> {
        p::read_active(self.read(Duration::from_secs(3)))
    }
    fn finish(mut self) -> (bool, String) {
        drop(self.child.stdin.take());
        let until = Instant::now() + Duration::from_secs(3);
        let status = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s;
            }
            if Instant::now() >= until {
                self.child.kill().unwrap();
                let _ = self.child.wait();
                self.reaped = true;
                panic!("mock fixture exceeded cleanup deadline");
            }
            thread::sleep(Duration::from_millis(10));
        };
        self.reaped = true;
        if let Some(w) = self.worker.take() {
            w.join().unwrap()
        }
        let mut trace = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut trace)
            .unwrap();
        (status.success(), trace)
    }
    fn kill_mock(&mut self) {
        // Only the known test fixture, never any real shell/Explorer.
        let _ = self.child.kill();
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        if !self.reaped {
            drop(self.child.stdin.take());
            self.kill_mock();
            let _ = self.child.wait();
        }
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
fn normal(fragment: bool) {
    let mut c = Peer::spawn("normal");
    let req = Request::new(true, 48).unwrap().encode();
    if fragment {
        for chunk in req.chunks(2) {
            c.send(chunk);
            thread::sleep(Duration::from_millis(5));
        }
    } else {
        c.send(&req);
    }
    assert_eq!(
        c.ready().unwrap(),
        Ready {
            hwnd: 123,
            pid: 456
        }
    );
    c.send(b"H");
    c.active().unwrap();
    let (ok, trace) = c.finish();
    assert!(ok, "{trace}");
    assert!(trace.contains("REQUEST true 48"));
    assert!(trace.contains("MOCK_ENTERED") && trace.contains("MOCK_RESTORED"));
}
fn valid_request() -> [u8; p::REQUEST_LEN] {
    Request::new(false, 40).unwrap().encode()
}

#[test]
fn real_process_zero_reservation_request_keeps_go_boundary() {
    for bottom in [false, true] {
        let mut c = Peer::spawn("normal");
        c.send(&Request::new(bottom, 0).unwrap().encode());
        assert_eq!(
            c.ready().unwrap(),
            Ready {
                hwnd: 123,
                pid: 456
            }
        );
        c.send(b"H");
        c.active().unwrap();
        let (ok, trace) = c.finish();
        assert!(ok, "{trace}");
        assert!(trace.contains(&format!("REQUEST {bottom} 0")));
        assert!(trace.contains("MOCK_ENTERED") && trace.contains("MOCK_RESTORED"));
    }
}
#[test]
fn real_process_coalesced_request() {
    normal(false);
}
#[test]
fn real_process_fragmented_request() {
    normal(true);
}
#[test]
fn real_process_eof_before_go_never_enters() {
    let mut c = Peer::spawn("normal");
    c.send(&valid_request());
    c.ready().unwrap();
    let (ok, trace) = c.finish();
    assert!(!ok && !trace.contains("MOCK_ENTERED"), "{trace}");
}
#[test]
fn real_process_snapshot_rejected_or_wrong_go_never_enters() {
    // Test the portable mock parent gate: missing/mismatching snapshot never
    // sends GO. Production additionally checks the actual ACL-protected file,
    // scope, geometry and live tray; those Win32 checks are not simulated.
    for snapshot in [
        None,
        Some(Ready {
            hwnd: 999,
            pid: 456,
        }),
    ] {
        let mut c = Peer::spawn("normal");
        c.send(&valid_request());
        let ready = c.ready().unwrap();
        assert_ne!(snapshot, Some(ready));
        let (ok, trace) = c.finish();
        assert!(!ok && !trace.contains("MOCK_ENTERED"), "{trace}");
    }
    let mut c = Peer::spawn("normal");
    c.send(&valid_request());
    c.ready().unwrap();
    c.send(b"G");
    let (ok, trace) = c.finish();
    assert!(!ok && !trace.contains("MOCK_ENTERED"), "{trace}");
}
#[test]
fn real_process_malformed_request_and_ready_fail_closed() {
    let mut c = Peer::spawn("normal");
    c.send(b"LS02\0\x20\0\0\0");
    assert!(c.ready().unwrap_err().to_string().contains("primary-only"));
    let (ok, trace) = c.finish();
    assert!(!ok && !trace.contains("MOCK_ENTERED"));
    let mut c = Peer::spawn("malformed-ready");
    c.send(&valid_request());
    assert!(c.ready().is_err());
    let (ok, trace) = c.finish();
    assert!(!ok && !trace.contains("MOCK_ENTERED"));
}
#[test]
fn real_process_lost_active_requires_cleanup() {
    let mut c = Peer::spawn("lost-active");
    c.send(&valid_request());
    c.ready().unwrap();
    c.send(b"H");
    assert_eq!(c.active().unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    let (ok, trace) = c.finish();
    assert!(!ok);
    assert!(trace.contains("MOCK_ENTERED") && trace.contains("MOCK_RESTORED"));
}
#[test]
fn real_process_early_exit_and_portable_timeout_adapter() {
    let mut c = Peer::spawn("early-exit");
    assert_eq!(c.ready().unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    let (ok, trace) = c.finish();
    assert!(!ok && !trace.contains("MOCK_ENTERED"));
    let mut c = Peer::spawn("timeout");
    c.send(&valid_request());
    assert_eq!(
        Ready::read_from(c.read(Duration::from_millis(150)))
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
    c.kill_mock();
    let (ok, trace) = c.finish();
    assert!(!ok && !trace.contains("MOCK_ENTERED"));
}
