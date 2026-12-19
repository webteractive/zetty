//! Wire format shared by the Zetty session server, its holders and clients.
//!
//! Every connection carries frames (`frame`): control messages as JSON
//! (`msg`), and terminal bytes in either direction as raw frames. The first
//! exchange negotiates a protocol version (`version`).

mod frame;
pub mod local;
mod msg;
mod version;

pub use frame::{Frame, MAX_FRAME, ProtoError, read_frame, write_frame};
pub use msg::{CreateSession, ErrorCode, Msg, SessionInfo, TailnetInfo};
pub use version::{
    HOLDERS, PROTOCOL, SUPPORTED, holder_window, negotiate, negotiate_with, supported, valid_name,
};

/// This build: the version, plus the commit and its date when built from a
/// git checkout. Every Zetty server binary reports it for `--version`.
pub const VERSION: &str = env!("ZETTY_VERSION");
