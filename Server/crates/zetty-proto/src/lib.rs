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
pub use msg::{AgentJobKind, CreateSession, ErrorCode, JobPhase, Msg, SessionInfo, TailnetInfo};
pub use version::{
    HOLDERS, PROTOCOL, SUPPORTED, holder_window, negotiate, negotiate_with, supported, valid_name,
};

/// This build: the version, plus the commit and its date when built from a
/// git checkout. Every Zetty server binary reports it for `--version`.
pub const VERSION: &str = env!("ZETTY_VERSION");

/// The variable a holder finds its session's own environment in (a JSON
/// list of `[name, value]` pairs), read and removed first thing: a
/// process's command line is open to every user on the machine (`ps`),
/// its environment only to its owner.
pub const HOLDER_ENV: &str = "ZETTY_HOLDER_ENV";

/// How long the server waits for the attached app to answer an
/// `AppRequest`; a client waiting on one waits a little longer, so it
/// hears the server's answer rather than its own timeout.
pub const APP_CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// `zetty move` answers once the move has landed or failed: an hour, as
/// the app's `ProjectMove.callLimit`.
pub const MOVE_CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3600);

/// How long the server waits for the app to answer `verb`.
pub fn app_call_timeout(verb: &str) -> std::time::Duration {
    if verb == "move" {
        MOVE_CALL_TIMEOUT
    } else {
        APP_CALL_TIMEOUT
    }
}
