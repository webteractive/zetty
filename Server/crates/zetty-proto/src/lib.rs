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
pub use msg::{CreateSession, ErrorCode, Msg, SessionInfo};
pub use version::{PROTOCOL, SUPPORTED, negotiate, valid_name};
