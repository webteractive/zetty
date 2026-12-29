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

use zetty_model::peers::{LinkPath, Node, Status};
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
    /// How data reaches the peer at `addr`: straight to it, or through a
    /// relay (a disco ping, so it can take up to `timeout`).
    fn path(&self, _addr: &str, _timeout: Duration) -> io::Result<LinkPath> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this node cannot tell the path",
        ))
    }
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
    /// Renames the running node's device.
    fn rename(&self, _name: &str) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this node cannot be renamed",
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

/// Where the name the app gave the device is kept, under the state root.
pub const NAME_FILE: &str = "tailnet-name";

/// The device's name: `ZETTY_TAILNET_NAME` when it is a Zetty name, else
/// the name the app gave it (`RenameTailnet`), else `zetty-<machine>`.
/// One device per machine: the app's and the server's are the same one.
pub fn device_name(state_root: &Path) -> String {
    let named = |n: &str| zetty_model::peers::is_zetty(n).then(|| n.to_owned());
    if let Some(name) = std::env::var("ZETTY_TAILNET_NAME")
        .ok()
        .as_deref()
        .and_then(named)
    {
        return name;
    }
    if let Some(name) = std::fs::read_to_string(state_root.join(NAME_FILE))
        .ok()
        .as_deref()
        .map(str::trim)
        .and_then(named)
    {
        return name;
    }
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most the buffer's length.
    let host = if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0 {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
        String::from_utf8_lossy(&buf[..end]).into_owned()
    } else {
        String::new()
    };
    zetty_model::peers::device_name(host.split('.').next().unwrap_or_default())
}

/// Keeps `name` for the node's next starts.
pub fn save_name(state_root: &Path, name: &str) -> io::Result<()> {
    crate::durable::write(&state_root.join(NAME_FILE), name.as_bytes())
}

/// One of Tailscale's log lines as zettyd's log takes it: every `http(s)://`
/// link blanked (a sign-in link enrolls this machine's device in whoever's
/// tailnet opens it, and the log is read and shared), and tsnet's sign-in
/// hint, repeated every few seconds while signed out, dropped (None).
pub fn tailscale_log_line(raw: &str) -> Option<String> {
    if raw.starts_with("To start this tsnet server") {
        return None;
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = ["http://", "https://"]
        .iter()
        .filter_map(|scheme| rest.find(scheme))
        .min()
    {
        out.push_str(&rest[..at]);
        out.push_str("<link>");
        let link = &rest[at..];
        let end = link.find(char::is_whitespace).unwrap_or(link.len());
        rest = &link[end..];
    }
    out.push_str(rest);
    Some(out)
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
    if let Some(t) = crate::loopback::from_env(signing_in, &device_name(state_root))? {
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

/// Lets the node's own saves of its sign-in be stopped for good, waiting
/// for one under way: an adoption writes the app's sign-in after, and no
/// late save of the old device (signed out on its way) may overwrite it.
#[derive(Default)]
pub struct SaveGate {
    stopped: std::sync::atomic::AtomicBool,
    lock: std::sync::Mutex<()>,
}

impl SaveGate {
    /// Runs `save` unless the gate is stopped.
    pub fn run(&self, save: impl FnOnce()) {
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if !self.stopped.load(std::sync::atomic::Ordering::SeqCst) {
            save();
        }
    }

    /// No save runs after this returns.
    pub fn stop(&self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        drop(self.lock.lock().unwrap_or_else(|e| e.into_inner()));
    }

    /// Saves run again (an adoption that failed before giving anything up).
    pub fn resume(&self) {
        self.stopped
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Stops the running node's saves of its sign-in (`SaveGate::stop`).
pub fn stop_saves() {
    #[cfg(feature = "tailnet")]
    crate::tailnet::SAVES.stop();
}

/// Lets the running node save its sign-in again (`SaveGate::resume`).
pub fn resume_saves() {
    #[cfg(feature = "tailnet")]
    crate::tailnet::SAVES.resume();
}

/// Deletes the backup a sign-in save leaves beside the state file (Linux),
/// which holds the device given up in an adoption; none is not an error.
pub fn drop_state_backup(state_root: &Path) -> io::Result<()> {
    let backup = crate::durable::backup_path(&state_root.join("tailnet-state"))?;
    match std::fs::remove_file(backup) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Saves `blob` as the node's sign-in, where the node's next start reads
/// it: the Keychain item or state file with the `tailnet` feature; in a
/// debug build without it, the stand-in's `<state>/tailnet-state`.
pub fn save_state(state_root: &Path, blob: &[u8]) -> io::Result<()> {
    #[cfg(feature = "tailnet")]
    {
        crate::node_state::NodeState::at(state_root).save(blob)
    }
    #[cfg(all(not(feature = "tailnet"), debug_assertions))]
    {
        crate::durable::write(&state_root.join("tailnet-state"), blob)
    }
    #[cfg(all(not(feature = "tailnet"), not(debug_assertions)))]
    {
        let _ = (state_root, blob);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this server has no Tailscale built in",
        ))
    }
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

#[cfg(test)]
mod save_gate_tests {
    use super::SaveGate;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn a_stopped_gate_saves_nothing_more() {
        let gate = SaveGate::default();
        let saves = AtomicUsize::new(0);
        gate.run(|| {
            saves.fetch_add(1, Ordering::SeqCst);
        });
        gate.stop();
        gate.run(|| {
            saves.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(saves.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_resumed_gate_saves_again() {
        let gate = SaveGate::default();
        let saves = AtomicUsize::new(0);
        gate.stop();
        gate.resume();
        gate.run(|| {
            saves.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(saves.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stopping_waits_for_a_save_under_way() {
        let gate = Arc::new(SaveGate::default());
        let done = Arc::new(AtomicUsize::new(0));
        let saving = {
            let (gate, done) = (gate.clone(), done.clone());
            std::thread::spawn(move || {
                gate.run(|| {
                    std::thread::sleep(Duration::from_millis(300));
                    done.store(1, Ordering::SeqCst);
                });
            })
        };
        std::thread::sleep(Duration::from_millis(50));
        gate.stop();
        assert_eq!(done.load(Ordering::SeqCst), 1, "stop returned mid-save");
        saving.join().unwrap();
    }
}

#[cfg(test)]
mod log_tests {
    use super::tailscale_log_line;

    /// A sign-in link enrolls this machine's device in whoever's tailnet
    /// opens it, and the log is read and shared: links never reach it.
    #[test]
    fn links_are_blanked_from_tailscale_lines() {
        assert_eq!(
            tailscale_log_line("To authenticate, visit: https://login.tailscale.com/a/abc123 now")
                .as_deref(),
            Some("To authenticate, visit: <link> now")
        );
        assert_eq!(
            tailscale_log_line("dial http://example.com:80/x failed").as_deref(),
            Some("dial <link> failed")
        );
        assert_eq!(
            tailscale_log_line("magicsock: ready").as_deref(),
            Some("magicsock: ready")
        );
    }

    /// tsnet repeats its sign-in hint every few seconds while signed out.
    #[test]
    fn the_repeated_sign_in_hint_is_dropped() {
        assert_eq!(
            tailscale_log_line("To start this tsnet server, restart with TS_AUTHKEY set"),
            None
        );
    }
}
