//! Reaching the supervisor and holders, and turning their answers into the
//! command line's exit codes.

use std::fmt;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use zetty_proto::{ErrorCode, Msg};
use zettyd::client::{Conn, DEFAULT_TIMEOUT};
use zettyd::dirs::ServerDirs;

/// Exit codes: 0 ok, then these.
pub const EXIT_ERROR: u8 = 1;
pub const EXIT_NO_SESSION: u8 = 2;
pub const EXIT_NO_SERVER: u8 = 3;
/// Wrong arguments: clap's own exit, and the app's `zetty` for a window
/// verb's (`ErrorCode::Usage`).
pub const EXIT_USAGE: u8 = 2;

#[derive(Debug)]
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
        CliError::new(EXIT_ERROR, plain(&e))
    }
}

/// An error in words: a system error without its "(os error N)", and a
/// read that timed out as that, not "Resource temporarily unavailable".
pub fn plain(e: &io::Error) -> String {
    if e.raw_os_error().is_none() {
        return e.to_string();
    }
    if matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ) {
        return "timed out waiting for an answer".to_owned();
    }
    let text = e.to_string();
    let text = text.rfind(" (os error ").map_or(&text[..], |i| &text[..i]);
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

pub const CLIENT: &str = concat!("zetty-rs ", env!("CARGO_PKG_VERSION"));

/// How long a server's answer may take: its own waits run to 60 s (an
/// app call), and an edit starts its holders one after another (5 s
/// each), so the hello's 10 s is too short for a request. The app's client
/// library waits as long.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(65);

/// How long a `Dial` may take: more than the server's own worst case
/// (its Tailscale status read, then its dial timeout).
const DIAL_WAIT: Duration = Duration::from_secs(30);

/// How long ssh may take to connect and the relay to answer.
const SSH_TIMEOUT: Duration = Duration::from_secs(30);

/// Which server the command talks to (`--server`, or `ZETTY_SERVER`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// This machine's.
    Local,
    /// `ssh:<host>`: through `ssh -T <host> zettyd relay`.
    Ssh(String),
    /// A tailnet peer, by name or address: dialled by this machine's server.
    Peer(String),
}

impl Target {
    pub fn parse(s: &str) -> Result<Target, CliError> {
        let s = s.trim();
        if s.is_empty() || s == "local" {
            return Ok(Target::Local);
        }
        match s.strip_prefix("ssh:") {
            // A leading "-" would reach ssh as an option.
            Some(host) if host.is_empty() || host.starts_with('-') => {
                Err(CliError::new(EXIT_ERROR, format!("not an ssh host: {s:?}")))
            }
            Some(host) => Ok(Target::Ssh(host.to_owned())),
            None => Ok(Target::Peer(s.to_owned())),
        }
    }

    fn label(&self) -> String {
        match self {
            Target::Local => "local".into(),
            Target::Ssh(host) => format!("ssh:{host}"),
            Target::Peer(p) => p.clone(),
        }
    }
}

static TARGET: OnceLock<Target> = OnceLock::new();

/// Sets the server every later connection goes to; once, from `main`.
pub fn set_target(target: Target) {
    let _ = TARGET.set(target);
}

/// Whether commands act on this machine's own server, where `$ZETTY_PANE`
/// names a pane of it.
pub fn is_local() -> bool {
    matches!(target(), Target::Local)
}

fn target() -> &'static Target {
    TARGET.get_or_init(|| Target::Local)
}

/// Connects to the target server's supervisor.
pub fn supervisor() -> Result<Conn, CliError> {
    match target() {
        Target::Local => local(),
        Target::Ssh(host) => over_ssh(host),
        Target::Peer(peer) => dial(peer),
    }
}

/// A hello the server refused for its protocol version, said as which
/// machine to update; anything else is `None`.
fn mismatch(e: &io::Error, target: &Target) -> Option<CliError> {
    let m = e
        .get_ref()?
        .downcast_ref::<zettyd::client::VersionMismatch>()?;
    let place = match target {
        Target::Local => "on this machine".to_owned(),
        other => format!("on {}", other.label()),
    };
    Some(CliError::new(
        EXIT_ERROR,
        m.advice("zettyd", "zetty-rs", &place),
    ))
}

fn unreachable(target: &Target, why: impl fmt::Display) -> CliError {
    CliError::new(
        EXIT_NO_SERVER,
        format!("cannot reach the server {}: {why}", target.label()),
    )
}

/// Runs `ssh -T <host> … zettyd relay` with one end of a socket pair as its
/// stdin and stdout, and says hello over the other. ssh's own messages (a
/// password prompt, an unknown host) reach this terminal as they are.
///
/// The remote command is `client::SSH_RELAY`, which finds zettyd where
/// `install.sh` puts it, under any login shell.
fn over_ssh(host: &str) -> Result<Conn, CliError> {
    let target = Target::Ssh(host.to_owned());
    let (mine, theirs) = UnixStream::pair()?;
    let theirs_out = theirs.try_clone()?;
    let mut ssh = Command::new("ssh")
        .args(["-T", host, zettyd::client::SSH_RELAY])
        .stdin(Stdio::from(OwnedFd::from(theirs)))
        .stdout(Stdio::from(OwnedFd::from(theirs_out)))
        .spawn()
        .map_err(|e| unreachable(&target, format!("cannot run ssh: {e}")))?;
    match Conn::over(mine, CLIENT, SSH_TIMEOUT) {
        Err(e) if let Some(m) = mismatch(&e, &target) => Err(m),
        Ok(conn) => {
            conn.set_timeout(Some(REQUEST_TIMEOUT))?;
            // ssh ends when this process closes its end.
            Ok(conn)
        }
        Err(e) => {
            let why = match zettyd::client::ssh_exit_code(&mut ssh, zettyd::client::SSH_EXIT_WAIT) {
                Some(3) => "zettyd is not running there".to_owned(),
                Some(255) => "ssh could not connect".to_owned(),
                Some(code) => format!("the relay ended with status {code} ({})", plain(&e)),
                None => plain(&e),
            };
            Err(unreachable(&target, why))
        }
    }
}

/// Asks this machine's server to dial `peer`, then says hello to it.
fn dial(peer: &str) -> Result<Conn, CliError> {
    let target = Target::Peer(peer.to_owned());
    let mut conn = local()?;
    // The server may take its status read and a whole dial timeout to
    // answer; any failure from here on is this target being out of reach.
    conn.set_timeout(Some(DIAL_WAIT))?;
    let answer = conn.request(Msg::Dial {
        peer: peer.to_owned(),
        app: false,
    });
    match answer.map_err(|e| unreachable(&target, plain(&e)))? {
        Msg::Dialed => {
            let conn = Conn::over(conn.into_stream(), CLIENT, DEFAULT_TIMEOUT).map_err(|e| {
                mismatch(&e, &target).unwrap_or_else(|| unreachable(&target, plain(&e)))
            })?;
            conn.set_timeout(Some(REQUEST_TIMEOUT))?;
            Ok(conn)
        }
        Msg::Error { message, .. } => Err(unreachable(&target, message)),
        other => Err(unexpected(&other)),
    }
}

/// Connects to the supervisor of this machine's server directory.
pub fn local() -> Result<Conn, CliError> {
    let dirs = ServerDirs::resolve()?;
    let conn = Conn::connect(&dirs.socket, CLIENT).map_err(|e| match e.kind() {
        _ if let Some(m) = mismatch(&e, &Target::Local) => m,
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => CliError::new(
            EXIT_NO_SERVER,
            "zettyd is not running: start it with `zettyd serve`",
        ),
        _ => CliError::new(
            EXIT_NO_SERVER,
            format!(
                "cannot reach zettyd at {}: {}",
                dirs.socket.display(),
                plain(&e)
            ),
        ),
    })?;
    conn.set_timeout(Some(REQUEST_TIMEOUT))?;
    Ok(conn)
}

/// Sends a request and turns an error reply into a `CliError`.
pub fn request(conn: &mut Conn, msg: Msg) -> Result<Msg, CliError> {
    let reply = conn.request(msg).map_err(|e| {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            // Every zettyd since the first release answers a request it
            // does not know (`Unsupported`); one built before that hangs
            // up instead, and so does one that stopped.
            return CliError::new(
                EXIT_ERROR,
                "the server closed the connection without answering: it stopped, or it is older than this zetty-rs (update zettyd)",
            );
        }
        CliError::from(e)
    })?;
    match reply {
        Msg::Error {
            code: ErrorCode::NotFound,
            message,
        } => Err(CliError::new(EXIT_NO_SESSION, message)),
        Msg::Error {
            code: ErrorCode::Usage,
            message,
        } => Err(CliError::new(EXIT_USAGE, message)),
        Msg::Error { message, .. } => Err(CliError::new(EXIT_ERROR, message)),
        reply => Ok(reply),
    }
}

/// A connection to `name`'s holder. This machine's: directly, from the
/// socket its server names, so a server restart (an update) never cuts an
/// attach. Another's: through that server (`Join`).
pub fn holder(name: &str) -> Result<Conn, CliError> {
    let not_answering = |e: io::Error| {
        CliError::new(
            EXIT_NO_SESSION,
            format!("session {name} is not answering: {}", plain(&e)),
        )
    };
    let mut sup = supervisor()?;
    if *target() == Target::Local {
        let socket = match request(
            &mut sup,
            Msg::Resolve {
                name: name.to_owned(),
            },
        )? {
            Msg::Resolved { socket } => PathBuf::from(socket),
            other => return Err(unexpected(&other)),
        };
        return Conn::to_holder(&socket, CLIENT, DEFAULT_TIMEOUT).map_err(not_answering);
    }
    match request(
        &mut sup,
        Msg::Join {
            name: name.to_owned(),
        },
    )? {
        Msg::Joined => {}
        other => return Err(unexpected(&other)),
    }
    Conn::over_to_holder(sup.into_stream(), CLIENT, DEFAULT_TIMEOUT).map_err(not_answering)
}

pub fn unexpected(m: &Msg) -> CliError {
    CliError::new(
        EXIT_ERROR,
        format!("unexpected reply from the server: {m:?}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_timed_out_read_is_said_in_words() {
        let (mut a, _b) = UnixStream::pair().unwrap();
        a.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        let e = a.read(&mut [0u8; 1]).unwrap_err();
        assert_eq!(plain(&e), "timed out waiting for an answer");
    }

    #[test]
    fn a_system_error_loses_its_number() {
        let e = UnixStream::connect("/nonexistent/zettyd.sock").unwrap_err();
        assert_eq!(plain(&e), "no such file or directory");
        let mine = io::Error::other("closed before replying");
        assert_eq!(plain(&mine), "closed before replying");
    }
}
