//! The portable wire parser used by the production Windows guard and mock
//! process tests. Only the transport differs. No system/window actions here.
//! A complete validated request, READY with a validated snapshot, then exact
//! GO byte authorize the production caller to begin its transaction.
use crate::policy::{handshake_tag, parse_handshake};
use std::io::{self, Read, Write};
pub const MAX_DIAGNOSTIC: usize = 512;
// No side can enqueue > this many bytes in a protocol phase; native private
// synchronous pipes are created with a 4096-byte buffer.
pub const MAX_FRAME: usize = MAX_DIAGNOSTIC + 3;
pub const REQUEST_LEN: usize = 9;
fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub bottom: bool,
    pub height: i32,
}
impl Request {
    pub fn new(bottom: bool, height: i32) -> io::Result<Self> {
        // Zero is an explicit auto-hide policy, not a missing value.
        // It is authenticated and checked against the pre-GO journal.
        if !(0..=512).contains(&height) {
            return Err(invalid("invalid dock reservation height"));
        }
        Ok(Self { bottom, height })
    }
    pub fn encode(self) -> [u8; REQUEST_LEN] {
        let mut b = [0; REQUEST_LEN];
        b[..4].copy_from_slice(handshake_tag(false));
        b[4] = u8::from(self.bottom);
        b[5..].copy_from_slice(&self.height.to_le_bytes());
        b
    }
    pub fn read_from(r: &mut impl Read) -> io::Result<Self> {
        let mut b = [0; REQUEST_LEN];
        r.read_exact(&mut b)?;
        let tag: [u8; 4] = b[..4].try_into().unwrap();
        if parse_handshake(&tag) != Some(false) {
            return Err(invalid("primary-only watchdog protocol required"));
        }
        let bottom = match b[4] {
            0 => false,
            1 => true,
            _ => return Err(invalid("invalid dock edge")),
        };
        Self::new(bottom, i32::from_le_bytes(b[5..].try_into().unwrap()))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready {
    pub hwnd: i64,
    pub pid: u32,
}
impl Ready {
    pub fn encode(self) -> [u8; 13] {
        let mut b = [0; 13];
        b[0] = b'R';
        b[1..9].copy_from_slice(&self.hwnd.to_le_bytes());
        b[9..].copy_from_slice(&self.pid.to_le_bytes());
        b
    }
    pub fn read_from(r: &mut impl Read) -> io::Result<Self> {
        read_status(r, b'R')?;
        let mut b = [0; 12];
        r.read_exact(&mut b)?;
        let hwnd = i64::from_le_bytes(b[..8].try_into().unwrap());
        let pid = u32::from_le_bytes(b[8..].try_into().unwrap());
        if hwnd == 0 || pid == 0 {
            return Err(invalid("invalid watchdog READY identity"));
        }
        Ok(Self { hwnd, pid })
    }
}
pub fn read_go(r: &mut impl Read) -> io::Result<()> {
    let mut b = [0];
    r.read_exact(&mut b)?;
    if b != *b"H" {
        return Err(invalid("watchdog expected exact GO byte"));
    }
    Ok(())
}
pub fn read_active(r: &mut impl Read) -> io::Result<()> {
    read_status(r, b'A')
}
fn read_status(r: &mut impl Read, expected: u8) -> io::Result<()> {
    let mut tag = [0];
    r.read_exact(&mut tag)?;
    if tag == [expected] {
        return Ok(());
    }
    if tag == *b"E" {
        let mut n = [0; 2];
        r.read_exact(&mut n)?;
        let n = u16::from_le_bytes(n) as usize;
        if n > MAX_DIAGNOSTIC {
            return Err(invalid("invalid watchdog diagnostic length"));
        }
        let mut msg = vec![0; n];
        r.read_exact(&mut msg)?;
        return Err(io::Error::other(format!(
            "watchdog: {}",
            String::from_utf8_lossy(&msg)
        )));
    }
    Err(invalid("unexpected watchdog status byte"))
}
pub fn write_error(w: &mut impl Write, e: &io::Error) -> io::Result<()> {
    let msg = e.to_string();
    let n = msg.len().min(MAX_DIAGNOSTIC);
    let mut b = Vec::with_capacity(n + 3);
    b.push(b'E');
    b.extend((n as u16).to_le_bytes());
    b.extend(&msg.as_bytes()[..n]);
    w.write_all(&b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    struct Fragments<R>(R, usize);
    impl<R: Read> Read for Fragments<R> {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            let n = b.len().min(self.1);
            self.0.read(&mut b[..n])
        }
    }
    #[test]
    fn old_buffered_peek_failure_is_reproducible_without_windows() {
        // Models the old Stdin BufReader's read-ahead: kernel-like source
        // already drained although 5 bytes remain in the buffered reader.
        let request = Request::new(false, 48).unwrap().encode();
        let mut r = std::io::BufReader::with_capacity(64, Cursor::new(request));
        let mut hello = [0; 4];
        r.read_exact(&mut hello).unwrap();
        assert_eq!(&hello, b"LS01");
        assert_eq!(r.get_ref().position(), 9);
        assert_eq!(r.buffer().len(), 5);
        // The old PeekNamedPipe loop would wait on an empty underlying
        // transport. A coherent exact parser/reader gets the pending bytes.
        let mut tail = [0; 5];
        r.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, &request[4..]);
    }
    #[test]
    fn coalesced_request_go_and_statuses_keep_exact_boundaries() {
        let req = Request::new(true, 48).unwrap();
        let mut bytes = req.encode().to_vec();
        bytes.push(b'H');
        let mut r = Cursor::new(bytes);
        assert_eq!(Request::read_from(&mut r).unwrap(), req);
        read_go(&mut r).unwrap();
        let ready = Ready {
            hwnd: 12345,
            pid: 42,
        };
        let mut reply = ready.encode().to_vec();
        reply.push(b'A');
        let mut r = Cursor::new(reply);
        assert_eq!(Ready::read_from(&mut r).unwrap(), ready);
        read_active(&mut r).unwrap();
    }
    #[test]
    fn explicit_zero_height_autohide_roundtrips_but_negative_height_fails() {
        for bottom in [false, true] {
            let request = Request::new(bottom, 0).unwrap();
            assert_eq!(
                Request::read_from(&mut Cursor::new(request.encode())).unwrap(),
                request
            );
            assert!(Request::new(bottom, -1).is_err());
            assert!(Request::new(bottom, 513).is_err());
        }
    }
    #[test]
    fn fragmented_headers_and_payload_are_exact() {
        let req = Request::new(false, 64).unwrap();
        let mut r = Fragments(Cursor::new(req.encode()), 1);
        assert_eq!(Request::read_from(&mut r).unwrap(), req);
        let ready = Ready { hwnd: 777, pid: 8 };
        let mut r = Fragments(Cursor::new(ready.encode()), 2);
        assert_eq!(Ready::read_from(&mut r).unwrap(), ready);
        let mut bytes = Vec::new();
        write_error(&mut bytes, &io::Error::other("ACL rejected")).unwrap();
        let mut r = Fragments(Cursor::new(bytes), 1);
        assert!(Ready::read_from(&mut r)
            .unwrap_err()
            .to_string()
            .contains("ACL rejected"));
    }
    #[test]
    fn malformed_and_truncated_frames_never_validate() {
        for b in [
            *b"LS02\0\x20\0\0\0",
            *b"LS01\x02\x20\0\0\0",
            *b"LS01\0\xff\xff\xff\xff",
        ] {
            assert!(Request::read_from(&mut Cursor::new(b)).is_err());
        }
        assert_eq!(
            Request::read_from(&mut Cursor::new(b"LS01"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert!(Ready::read_from(&mut Cursor::new(Ready { hwnd: 0, pid: 1 }.encode())).is_err());
        assert!(read_go(&mut Cursor::new(b"A")).is_err());
        assert!(read_active(&mut Cursor::new(b"R")).is_err());
        assert!(read_active(&mut Cursor::new(b"E\x01\x02")).is_err());
        assert!(read_active(&mut Cursor::new(b"E\x04\0x")).is_err());
    }
    #[test]
    fn bounded_diagnostics_and_lost_active_signal() {
        let mut bytes = Vec::new();
        write_error(&mut bytes, &io::Error::other("x".repeat(4000))).unwrap();
        assert_eq!(bytes.len(), MAX_FRAME);
        assert!(read_active(&mut Cursor::new(bytes)).is_err());
        assert_eq!(
            read_active(&mut Cursor::new([])).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
