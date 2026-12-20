//! Framing: `[u32 big-endian length of kind + payload][u8 kind][payload]`.

use std::io::{self, Read, Write};

use crate::msg::Msg;

/// The largest frame accepted, kind byte included. A larger length is refused
/// before anything is allocated for it.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

const KIND_CONTROL: u8 = 0;
const KIND_OUTPUT: u8 = 1;
/// The kind byte of an input frame, for a reader that looks ahead.
pub const KIND_INPUT: u8 = 2;

#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// A control message, JSON on the wire.
    Control(Msg),
    /// Bytes the session's program wrote, on their way to a client.
    Output(Vec<u8>),
    /// Bytes for the session's program, from a client.
    Input(Vec<u8>),
}

#[derive(Debug)]
pub enum ProtoError {
    Io(io::Error),
    TooLarge(usize),
    BadKind(u8),
    BadJson(serde_json::Error),
    /// The stream ended inside a frame.
    Truncated,
}

impl std::fmt::Display for ProtoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::TooLarge(n) => write!(f, "frame of {n} bytes is over the {MAX_FRAME} limit"),
            Self::BadKind(k) => write!(f, "unknown frame kind {k}"),
            Self::BadJson(e) => write!(f, "bad control message: {e}"),
            Self::Truncated => write!(f, "connection ended inside a frame"),
        }
    }
}

impl std::error::Error for ProtoError {}

impl From<io::Error> for ProtoError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

pub fn write_frame(w: &mut impl Write, f: &Frame) -> io::Result<()> {
    let (kind, json);
    let payload: &[u8] = match f {
        Frame::Control(m) => {
            kind = KIND_CONTROL;
            json = serde_json::to_vec(m).map_err(io::Error::other)?;
            &json
        }
        Frame::Output(b) => {
            kind = KIND_OUTPUT;
            b
        }
        Frame::Input(b) => {
            kind = KIND_INPUT;
            b
        }
    };
    let len = payload.len() + 1;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            ProtoError::TooLarge(len),
        ));
    }
    let mut head = [0u8; 5];
    head[..4].copy_from_slice(&(len as u32).to_be_bytes());
    head[4] = kind;
    w.write_all(&head)?;
    w.write_all(payload)?;
    w.flush()
}

/// Reads one frame. `Ok(None)` is a clean end of stream between frames.
pub fn read_frame(r: &mut impl Read) -> Result<Option<Frame>, ProtoError> {
    let mut len_bytes = [0u8; 4];
    match read_full(r, &mut len_bytes)? {
        0 => return Ok(None),
        4 => {}
        _ => return Err(ProtoError::Truncated),
    }
    let len = u32::from_be_bytes(len_bytes) as usize;
    if len > MAX_FRAME {
        return Err(ProtoError::TooLarge(len));
    }
    if len == 0 {
        return Err(ProtoError::Truncated);
    }
    let mut kind = [0u8; 1];
    if read_full(r, &mut kind)? != 1 {
        return Err(ProtoError::Truncated);
    }
    if !matches!(kind[0], KIND_CONTROL | KIND_OUTPUT | KIND_INPUT) {
        return Err(ProtoError::BadKind(kind[0]));
    }
    let mut payload = vec![0u8; len - 1];
    if read_full(r, &mut payload)? != payload.len() {
        return Err(ProtoError::Truncated);
    }
    Ok(Some(match kind[0] {
        KIND_CONTROL => {
            Frame::Control(serde_json::from_slice(&payload).map_err(ProtoError::BadJson)?)
        }
        KIND_OUTPUT => Frame::Output(payload),
        _ => Frame::Input(payload),
    }))
}

/// Reads until `buf` is full or the stream ends; returns how much was read.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}
