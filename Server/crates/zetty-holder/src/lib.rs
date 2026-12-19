//! One Zetty session: a pty, its process group and a Ghostty terminal, kept
//! by its own holder process and served on a Unix socket.

pub mod grants;
pub mod meta;
pub mod pty;
pub mod replay;
pub mod server;
pub mod session;
mod vt;

/// The protocol this holder speaks; recorded in its meta file so a newer
/// supervisor knows what it found.
pub const HOLDER_PROTOCOL: u16 = zetty_proto::PROTOCOL;
