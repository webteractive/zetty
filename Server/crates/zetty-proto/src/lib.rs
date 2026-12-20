//! Wire format shared by the Zetty session server, its holders and clients.
//!
//! Every connection carries frames (`frame`): control messages as JSON
//! (`msg`), and terminal bytes in either direction as raw frames. The first
//! exchange negotiates a protocol version (`version`). `client` is the
//! blocking connection every client uses: zettyd to its holders, the
//! command line, and the app's library (which links nothing of the server).

pub mod client;
mod frame;
pub mod local;
mod msg;
mod version;

pub use frame::{Frame, KIND_INPUT, MAX_FRAME, ProtoError, read_frame, write_frame};
pub use msg::{CreateSession, ErrorCode, Msg, SessionInfo, TailnetInfo};
pub use version::{
    HOLDERS, PROTOCOL, SUPPORTED, holder_window, negotiate, negotiate_with, supported, valid_name,
};

/// This build: the version, plus the commit and its date when built from a
/// git checkout. Every Zetty server binary reports it for `--version`.
pub const VERSION: &str = env!("ZETTY_VERSION");

/// How long the server waits for the attached app to answer an
/// `AppRequest`; a client waiting on one waits a little longer, so it
/// hears the server's answer rather than its own timeout.
pub const APP_CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
