//! Reaching the supervisor and holders, and turning their answers into the
//! command line's exit codes.

use std::fmt;
use std::io;
use std::path::PathBuf;

use zetty_proto::{ErrorCode, Msg};
use zettyd::client::Conn;
use zettyd::dirs::ServerDirs;

/// Exit codes: 0 ok, then these.
pub const EXIT_ERROR: u8 = 1;
pub const EXIT_NO_SESSION: u8 = 2;
pub const EXIT_NO_SERVER: u8 = 3;

pub struct CliError {
    pub code: u8,
    pub message: String,
}

impl CliError {
    pub fn new(code: u8, message: impl Into<String>) -> CliError {
        CliError {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<io::Error> for CliError {
    fn from(e: io::Error) -> CliError {
        CliError::new(EXIT_ERROR, e.to_string())
    }
}

const CLIENT: &str = concat!("zetty-rs ", env!("CARGO_PKG_VERSION"));

/// Connects to the supervisor of this machine's server directory.
pub fn supervisor() -> Result<Conn, CliError> {
    let dirs = ServerDirs::resolve()?;
    Conn::connect(&dirs.socket, CLIENT).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => CliError::new(
            EXIT_NO_SERVER,
            "zettyd is not running: start it with `zettyd serve`",
        ),
        _ => CliError::new(
            EXIT_NO_SERVER,
            format!("cannot reach zettyd at {}: {e}", dirs.socket.display()),
        ),
    })
}

/// Sends a request and turns an error reply into a `CliError`.
pub fn request(conn: &mut Conn, msg: Msg) -> Result<Msg, CliError> {
    match conn.request(msg)? {
        Msg::Error {
            code: ErrorCode::NotFound,
            message,
        } => Err(CliError::new(EXIT_NO_SESSION, message)),
        Msg::Error { message, .. } => Err(CliError::new(EXIT_ERROR, message)),
        reply => Ok(reply),
    }
}

/// Asks the supervisor for `name`'s holder socket, then connects to it.
pub fn holder(name: &str) -> Result<Conn, CliError> {
    let mut sup = supervisor()?;
    let socket = match request(
        &mut sup,
        Msg::Resolve {
            name: name.to_owned(),
        },
    )? {
        Msg::Resolved { socket } => PathBuf::from(socket),
        other => return Err(unexpected(&other)),
    };
    Conn::connect(&socket, CLIENT).map_err(|e| {
        CliError::new(
            EXIT_NO_SESSION,
            format!("session {name} is not answering: {e}"),
        )
    })
}

pub fn unexpected(m: &Msg) -> CliError {
    CliError::new(
        EXIT_ERROR,
        format!("unexpected reply from the server: {m:?}"),
    )
}
