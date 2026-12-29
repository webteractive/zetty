//! The framed connection a move runs over, blocking: control messages,
//! and a file's bytes as `Input` frames of at most `CHUNK`.

use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use zetty_proto::{ErrorCode, Frame, Msg, read_frame, write_frame};

/// The most bytes in one `Input` frame.
pub const CHUNK: usize = 1 << 20;

/// How long either side waits on the other: landing a large project (the
/// renames, a git checkout) happens between two frames.
const WAIT: Duration = Duration::from_secs(600);

pub struct Link {
    s: UnixStream,
    /// The move's state, shared with its `CutOnDrop`.
    cut: Gate,
}

impl Link {
    pub fn new(s: UnixStream) -> io::Result<Link> {
        s.set_nonblocking(false)?;
        s.set_read_timeout(Some(WAIT))?;
        s.set_write_timeout(Some(WAIT))?;
        Ok(Link {
            s,
            cut: Gate::default(),
        })
    }

    /// Reads nothing more once the `CutOnDrop` that gave `gate` is dropped.
    pub fn cancelled_by(mut self, gate: Gate) -> Link {
        self.cut = gate;
        self
    }

    /// Whether the connection was cut: nothing may land after that.
    pub fn is_cut(&self) -> bool {
        self.cut.0.load(Ordering::SeqCst) == CUT
    }

    /// Claims the move for landing, at the last point before anything
    /// changes: refused if the connection was cut first. A cut after this
    /// lets the landing finish (the source, hearing nothing, calls the move
    /// uncertain), so a cut either stops the landing or came after it began.
    pub fn begin_landing(&self) -> Result<(), String> {
        match self
            .cut
            .0
            .compare_exchange(OPEN, LANDING, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) | Err(LANDING) => Ok(()),
            Err(_) => Err("the move was stopped: this Mac stopped serving".to_owned()),
        }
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

    fn refuse_if_cut(&self) -> io::Result<()> {
        if self.is_cut() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "the move was stopped: this Mac stopped serving",
            ));
        }
        Ok(())
    }

    /// The next control message.
    pub fn recv(&mut self) -> io::Result<Msg> {
        self.refuse_if_cut()?;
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
            self.link.refuse_if_cut()?;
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
pub struct CutOnDrop {
    s: UnixStream,
    gate: Gate,
}

const OPEN: u8 = 0;
const LANDING: u8 = 1;
const CUT: u8 = 2;

/// A move's state: open, landing, or cut. Landing and the cut exclude
/// each other.
#[derive(Clone, Default)]
pub struct Gate(Arc<AtomicU8>);

impl CutOnDrop {
    pub fn new(s: &UnixStream) -> io::Result<CutOnDrop> {
        Ok(CutOnDrop {
            s: s.try_clone()?,
            gate: Gate::default(),
        })
    }

    /// Cut once this is dropped, for `Link::cancelled_by`.
    pub fn flag(&self) -> Gate {
        self.gate.clone()
    }
}

impl Drop for CutOnDrop {
    fn drop(&mut self) {
        // A landing already under way is left to finish.
        let _ = self
            .gate
            .0
            .compare_exchange(OPEN, CUT, Ordering::SeqCst, Ordering::SeqCst);
        let _ = self.s.shutdown(std::net::Shutdown::Both);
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

    // Security review 2026-12-29: a message already queued (a MoveLand) is
    // not acted on once the connection is cut.
    #[test]
    fn a_queued_message_is_not_read_after_the_cut() {
        let (a, b) = UnixStream::pair().unwrap();
        let cut = CutOnDrop::new(&a).unwrap();
        let mut link = Link::new(a).unwrap().cancelled_by(cut.flag());
        let mut other = Link::new(b).unwrap();
        other
            .send(Msg::MoveLand {
                manifest: serde_json::Value::Null,
                root_mode: None,
                git: serde_json::Value::Null,
            })
            .unwrap();
        drop(cut);
        assert!(link.recv().is_err());
        assert!(link.is_cut());
    }

    // Security review 2026-12-29: landing and the cut exclude each other.
    #[test]
    fn a_cut_before_landing_stops_it_and_one_after_does_not() {
        let (a, _b) = UnixStream::pair().unwrap();
        let cut = CutOnDrop::new(&a).unwrap();
        let link = Link::new(a.try_clone().unwrap())
            .unwrap()
            .cancelled_by(cut.flag());
        drop(cut);
        assert!(link.begin_landing().is_err());

        let (a, _b) = UnixStream::pair().unwrap();
        let cut = CutOnDrop::new(&a).unwrap();
        let link = Link::new(a).unwrap().cancelled_by(cut.flag());
        assert!(link.begin_landing().is_ok());
        drop(cut);
        assert!(
            !link.is_cut(),
            "the landing goes on; the source hears nothing back"
        );
    }
}
