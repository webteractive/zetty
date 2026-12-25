//! Reaching the server from other machines over a tailnet. A `Transport`
//! is this server's node: Tailscale's (the `tailnet` feature), or in debug
//! builds a loopback stand-in for tests (`ZETTY_TEST_TAILNET`). Every
//! connection it brings is a Unix stream (the Go bridge splices tsnet's to
//! a socketpair), served like a local one once its peer is admitted.

use std::io;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use zetty_model::peers::{Node, Status};
use zetty_proto::TailnetInfo;

/// The server protocol's port on the machine's one Zetty device.
/// `ZETTY_SERVER_PORT` (1024–65535) moves it.
pub const SERVER_PORT: u16 = 47392;
/// Other Macs' port on the same device (the app's `RemoteProtocol.port`):
/// zettyd takes its callers and hands them to the app.
/// `ZETTY_REMOTE_PORT` (1024–65535) moves it.
pub const APP_PORT: u16 = 47391;

pub fn server_port() -> u16 {
    port_from(
        std::env::var("ZETTY_SERVER_PORT").ok().as_deref(),
        SERVER_PORT,
    )
}

pub fn app_port() -> u16 {
    port_from(std::env::var("ZETTY_REMOTE_PORT").ok().as_deref(), APP_PORT)
}

/// `value` as a port when it is a whole number from 1024 up, else `default`.
fn port_from(value: Option<&str>, default: u16) -> u16 {
    value
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p >= 1024)
        .unwrap_or(default)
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
    /// How the node stands, for `zettyd tailnet status`.
    fn info(&self) -> TailnetInfo {
        match self.status() {
            Ok(status) => info_from(&status),
            Err(e) => TailnetInfo {
                state: "Unknown".into(),
                error: Some(e.to_string()),
                ..TailnetInfo::default()
            },
        }
    }
    /// Signs in: the page to open, or how it stands if already in.
    fn login(&self) -> io::Result<TailnetInfo> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this node cannot sign in",
        ))
    }
    fn logout(&self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this node cannot sign out",
        ))
    }
}

/// What a status says about the node.
pub fn info_from(status: &Status) -> TailnetInfo {
    TailnetInfo {
        state: status.backend.clone(),
        // What other machines list and dial it by.
        name: status.me.as_ref().map(zetty_model::peers::listed_name),
        address: status
            .me
            .as_ref()
            .and_then(|m| m.addresses.first().cloned()),
        ..TailnetInfo::default()
    }
}

pub trait Listener: Send {
    /// The next connection and its peer's address; blocks.
    fn accept(&self) -> io::Result<(UnixStream, String)>;
}

/// Starts this server's node, if it has one to start: the loopback
/// stand-in when a debug build is asked for it; else, with the `tailnet`
/// feature, Tailscale's node when it has a saved sign-in or a test auth key,
/// or always when `signing_in`. Nothing is started otherwise: a server that
/// was never signed in opens no network connection.
pub fn start(state_root: &Path, signing_in: bool) -> io::Result<Option<Arc<dyn Transport>>> {
    #[cfg(debug_assertions)]
    if let Some(t) = crate::loopback::from_env(signing_in)? {
        return Ok(Some(Arc::new(t)));
    }
    #[cfg(feature = "tailnet")]
    {
        Ok(crate::tailnet::start(state_root, signing_in)?
            .map(|n| Arc::new(n) as Arc<dyn Transport>))
    }
    #[cfg(not(feature = "tailnet"))]
    {
        let _ = state_root;
        if signing_in {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "this zettyd was built without Tailscale (the tailnet feature)",
            ));
        }
        Ok(None)
    }
}

/// The saved sign-in is behind a locked login Keychain (a server started
/// over SSH, or before the first unlock): readable once it is unlocked, so
/// the start is tried again then, never forgotten.
#[derive(Debug)]
pub struct KeychainLocked;

impl std::fmt::Display for KeychainLocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the login Keychain is locked: unlock it and the node starts")
    }
}

impl std::error::Error for KeychainLocked {}

pub fn keychain_locked() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, KeychainLocked)
}

pub fn is_keychain_locked(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|r| r.is::<KeychainLocked>())
}

/// Forgets the node's saved sign-in (after a start that could not use it).
pub fn forget(state_root: &Path) -> io::Result<()> {
    #[cfg(feature = "tailnet")]
    {
        crate::node_state::NodeState::at(state_root).clear()
    }
    #[cfg(not(feature = "tailnet"))]
    {
        let _ = state_root;
        Ok(())
    }
}

#[cfg(test)]
mod port_tests {
    use super::*;

    #[test]
    fn server_port_reads_its_variable_and_refuses_low_ports() {
        assert_eq!(port_from(Some("50000"), SERVER_PORT), 50000);
        assert_eq!(port_from(Some("80"), SERVER_PORT), 47392);
        assert_eq!(port_from(Some("x"), SERVER_PORT), 47392);
        assert_eq!(port_from(None, APP_PORT), 47391);
    }
}
