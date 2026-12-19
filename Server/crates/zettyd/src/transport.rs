//! Reaching the server from other machines over a tailnet. A `Transport`
//! is this server's node: Tailscale's (the `tailnet` feature), or in debug
//! builds a loopback stand-in for tests (`ZETTY_TEST_TAILNET`). Every
//! connection it brings is a Unix stream (the Go bridge splices tsnet's to
//! a socketpair), served like a local one once its peer is admitted.

use std::io;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

use zetty_model::peers::{Node, Status};

/// The port every Zetty listens on, on its own tailnet node: the app's
/// `RemoteProtocol.port`. `ZETTY_REMOTE_PORT` (1024–65535) moves it.
pub const PORT: u16 = 47391;

pub fn port() -> u16 {
    std::env::var("ZETTY_REMOTE_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p >= 1024)
        .unwrap_or(PORT)
}

/// How long a peer's WhoIs may take before it is refused.
pub const WHOIS_TIMEOUT: Duration = Duration::from_secs(5);

pub trait Transport: Send + Sync {
    /// This server's own node.
    fn me(&self) -> io::Result<Node>;
    /// Listens on the node only, never on the machine's interfaces.
    fn listen(&self, port: u16) -> io::Result<Box<dyn Listener>>;
    /// Who is at `addr` (a peer's `ip:port` or address); None if unknown.
    fn whois(&self, addr: &str) -> io::Result<Option<Node>>;
    /// A connection to another node.
    fn dial(&self, addr: &str, port: u16, timeout: Duration) -> io::Result<UnixStream>;
    /// The node's view of the tailnet.
    fn status(&self) -> io::Result<Status>;
}

pub trait Listener: Send {
    /// The next connection and its peer's address; blocks.
    fn accept(&self) -> io::Result<(UnixStream, String)>;
}

/// The transport this server runs, if any.
pub fn from_env() -> io::Result<Option<Arc<dyn Transport>>> {
    #[cfg(debug_assertions)]
    if let Some(t) = crate::loopback::from_env()? {
        return Ok(Some(Arc::new(t)));
    }
    Ok(None)
}
