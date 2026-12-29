//! The framed connection a move runs over, blocking: control messages,
//! and a file's bytes as `Input` frames of at most `CHUNK`.

use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use zetty_proto::{ErrorCode, Frame, Msg, read_frame, write_frame};

/// The most bytes in one `Input` frame.
pub const CHUNK: usize = 1 << 20;

/// How long either side waits on the other: landing a large project (the
/// renames, a git checkout) happens between two frames.
const WAIT: Duration = Duration::from_secs(600);

pub struct Link {
    s: UnixStream,
}

impl Link {
    pub fn new(s: UnixStream) -> io::Result<Link> {
        s.set_nonblocking(false)?;
        s.set_read_timeout(Some(WAIT))?;
        s.set_write_timeout(Some(WAIT))?;
        Ok(Link { s })
    }

    pub fn send(&mut self, m: Msg) -> io::Result<()> {
        write_frame(&mut &self.s, &Frame::Control(m))
    }

    pub fn send_bytes(&mut self, b: &[u8]) -> io::Result<()> {
        write_frame(&mut &self.s, &Frame::Input(b.to_vec()))
    }

    /// Says why, as a refusal, and ends the exchange.
    pub fn refuse(&mut self, why: impl Into<String>) {
        let _ = self.send(Msg::Error {
            code: ErrorCode::Refused,
            message: why.into(),
        });
    }

    /// The next control message.
    pub fn recv(&mut self) -> io::Result<Msg> {
        match read_frame(&mut &self.s) {
            Ok(Some(Frame::Control(m))) => Ok(m),
            Ok(Some(_)) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bytes where a message was expected",
            )),
            Ok(None) => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the other Mac went away",
            )),
            Err(zetty_proto::ProtoError::Io(e)) => Err(e),
            Err(e) => Err(io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
        }
    }

    /// The next `size` bytes, from `Input` frames that hold no more.
    pub fn bytes(&mut self, size: u64) -> BytesIn<'_> {
        BytesIn {
            link: self,
            left: size,
            buf: Vec::new(),
            at: 0,
        }
    }
}

pub struct BytesIn<'a> {
    link: &'a mut Link,
    left: u64,
    buf: Vec<u8>,
    at: usize,
}

impl Read for BytesIn<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at == self.buf.len() {
            if self.left == 0 {
                return Ok(0);
            }
            match read_frame(&mut &self.link.s) {
                Ok(Some(Frame::Input(v))) if !v.is_empty() && v.len() as u64 <= self.left => {
                    self.left -= v.len() as u64;
                    self.buf = v;
                    self.at = 0;
                }
                Ok(Some(Frame::Input(_))) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "a file's bytes did not match its size",
                    ));
                }
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "a file arrived short",
                    ));
                }
                Err(zetty_proto::ProtoError::Io(e)) => return Err(e),
                Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
            }
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// Holds a handle to a move's connection; dropped, it cuts the
/// connection both ways, so the move's blocking reads and writes end.
pub struct CutOnDrop(UnixStream);

impl CutOnDrop {
    pub fn new(s: &UnixStream) -> io::Result<CutOnDrop> {
        Ok(CutOnDrop(s.try_clone()?))
    }
}

impl Drop for CutOnDrop {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Security review 2026-12-29: a move's blocking reads end when its
    // connection is cut (the server turned off), though another handle to
    // the socket is still open.
    #[test]
    fn cutting_ends_the_other_sides_reads() {
        let (a, b) = UnixStream::pair().unwrap();
        let cut = CutOnDrop::new(&a).unwrap();
        b.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        drop(cut);
        let mut buf = [0u8; 1];
        assert_eq!((&b).read(&mut buf).unwrap(), 0);
        drop(a);
    }
}
