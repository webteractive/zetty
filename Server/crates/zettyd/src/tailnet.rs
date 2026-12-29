//! Tailscale's node, linked from `Bridge/tailnet` (Go, tsnet) with the
//! `tailnet` feature. The bridge holds one node per process; this is its
//! `Transport`. Its C API is `Bridge/tailnet/include/zetty_tailnet.h`.

use std::collections::HashMap;
use std::ffi::{CStr, CString, OsString, c_char, c_int};
use std::io;
use std::os::fd::FromRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use zetty_model::peers::{self, LinkPath, Node as PeerNode, Status};
use zetty_proto::TailnetInfo;
use zetty_proto::local::ensure_private_dir;

use crate::node_state::{NodeState, Saved};
use crate::transport::{Listener, Transport, info_from};

type StateCb = extern "C" fn(*const c_char);
type PersistCb = extern "C" fn(*const u8, usize);
type LogCb = extern "C" fn(*const c_char);

unsafe extern "C" {
    fn zt_prepare_env();
    #[allow(clippy::too_many_arguments)]
    fn zt_start(
        dir: *mut c_char,
        hostname: *mut c_char,
        authkey: *mut c_char,
        ephemeral: c_int,
        blob: *mut u8,
        blob_len: usize,
        state_cb: Option<StateCb>,
        persist_cb: Option<PersistCb>,
        log_cb: Option<LogCb>,
        err: *mut *mut c_char,
    ) -> c_int;
    fn zt_login(err: *mut *mut c_char) -> c_int;
    fn zt_logout(err: *mut *mut c_char) -> c_int;
    fn zt_set_hostname(name: *mut c_char, err: *mut *mut c_char) -> c_int;
    fn zt_status_json() -> *mut c_char;
    fn zt_whois_json(addr: *mut c_char) -> *mut c_char;
    fn zt_ping_json(ip: *mut c_char, timeout_ms: c_int) -> *mut c_char;
    fn zt_listen(port: u16, err: *mut *mut c_char) -> c_int;
    fn zt_accept(id: c_int, remote: *mut c_char, remote_len: usize) -> c_int;
    fn zt_dial(ip: *mut c_char, port: u16, timeout_ms: c_int, err: *mut *mut c_char) -> c_int;
    fn zt_free(p: *mut c_char);
}

/// `ZETTY_TAILSCALE_AUTH_KEY_FILE`: an unattended test server enrolls with
/// that auth key as an ephemeral node whose state lives only in memory.
pub const AUTH_KEY_FILE: &str = "ZETTY_TAILSCALE_AUTH_KEY_FILE";
/// How long `login` waits for Tailscale's sign-in page.
const LOGIN_WAIT: Duration = Duration::from_secs(15);

/// Gives the node its tuning (no logs leave the machine, quick keepalives)
/// inside Go alone: `zt_prepare_env` puts the process's environment back as
/// it was, so holders inherit the user's own values. First thing in `main`,
/// before any thread: it calls setenv. A server started from an older Zetty
/// pane inherited the app's node tuning; holders never get those values
/// (`spawn::keep_from_holders`).
pub fn prepare_env() {
    // SAFETY: no other thread runs yet.
    unsafe { zt_prepare_env() }
    let env: HashMap<OsString, OsString> = std::env::vars_os().collect();
    crate::spawn::keep_from_holders(inherited_tuning(&env));
}

/// What `zt_prepare_env` gives the node (`Bridge/tailnet/bridge.go`; keep
/// in step).
const NODE_TUNING: [(&str, &str); 3] = [
    ("TS_NO_LOGS_NO_SUPPORT", "true"),
    ("TS_NETSTACK_KEEPALIVE_IDLE", "10s"),
    ("TS_NETSTACK_KEEPALIVE_INTERVAL", "3s"),
];

/// Each node tuning value this process holds as the node sets it, which
/// only an older Zetty's pane passed on: holders get none of those. Any
/// other value is the user's own and passes on.
fn inherited_tuning(env: &HashMap<OsString, OsString>) -> Vec<(OsString, Option<OsString>)> {
    NODE_TUNING
        .iter()
        .filter(|(k, v)| env.get(&OsString::from(k)) == Some(&OsString::from(v)))
        .map(|(k, _)| (OsString::from(k), None))
        .collect()
}

/// The last state the node reported: `{"state","authURL","error","browse"}`.
#[derive(Default, Clone)]
struct Event {
    state: String,
    auth_url: Option<String>,
    error: Option<String>,
    browse: bool,
}

static EVENT: Mutex<Option<Event>> = Mutex::new(None);
static EVENT_CHANGED: Condvar = Condvar::new();
static SAVER: OnceLock<Mutex<mpsc::Sender<Vec<u8>>>> = OnceLock::new();

/// Takes a string the bridge allocated, freeing it.
fn take(p: *mut c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: a NUL-terminated string from the bridge, freed once here.
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    unsafe { zt_free(p) };
    Some(s)
}

fn cstring(s: &str) -> io::Result<CString> {
    CString::new(s).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL in a string"))
}

/// Runs a bridge call that reports failure as -1 and an error string.
fn call(f: impl FnOnce(*mut *mut c_char) -> c_int) -> io::Result<c_int> {
    let mut err: *mut c_char = std::ptr::null_mut();
    let rc = f(&mut err);
    let message = take(err);
    if rc < 0 {
        return Err(io::Error::other(
            message.unwrap_or_else(|| "Tailscale failed".into()),
        ));
    }
    Ok(rc)
}

extern "C" fn on_state(json: *const c_char) {
    if json.is_null() {
        return;
    }
    // SAFETY: the bridge passes a NUL-terminated string for this call only.
    let raw = unsafe { CStr::from_ptr(json) }.to_bytes();
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return;
    };
    let text = |k: &str| {
        v.get(k)
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let event = Event {
        state: text("state").unwrap_or_default(),
        auth_url: text("authURL"),
        error: text("error"),
        browse: v.get("browse").and_then(|b| b.as_bool()).unwrap_or(false),
    };
    if let Ok(mut last) = EVENT.lock() {
        *last = Some(event);
        EVENT_CHANGED.notify_all();
    }
}

/// The node's saves of its sign-in; stopped for good by an adoption.
pub static SAVES: std::sync::LazyLock<crate::transport::SaveGate> =
    std::sync::LazyLock::new(Default::default);

/// Called under the bridge's store lock: copies and queues, so saves reach
/// the Keychain in order without holding Tailscale up.
extern "C" fn on_persist(blob: *const u8, len: usize) {
    if blob.is_null() || len == 0 {
        return;
    }
    // SAFETY: the bridge passes `len` readable bytes for this call only.
    let bytes = unsafe { std::slice::from_raw_parts(blob, len) }.to_vec();
    if let Some(saver) = SAVER.get()
        && let Ok(tx) = saver.lock()
    {
        let _ = tx.send(bytes);
    }
}

extern "C" fn on_log(line: *const c_char) {
    if line.is_null() {
        return;
    }
    // SAFETY: as on_state.
    let line = unsafe { CStr::from_ptr(line) }.to_string_lossy();
    if let Some(line) = crate::transport::tailscale_log_line(&line) {
        log(format_args!("zettyd: tailscale: {line}"));
    }
}

/// A line to stderr that never panics: `eprintln!` panics when the write
/// fails (a closed terminal after `zettyd serve &`), and a panic in a
/// callback from Go aborts the server.
fn log(line: std::fmt::Arguments) {
    use std::io::Write;
    let _ = writeln!(io::stderr().lock(), "{line}");
}

/// The auth key in `path`, which must be a regular file of this user's
/// that only they can read.
fn read_auth_key(path: &Path) -> io::Result<String> {
    let meta = std::fs::symlink_metadata(path)?;
    // SAFETY: getuid cannot fail.
    let me = unsafe { libc::getuid() };
    if !meta.is_file() || meta.uid() != me || meta.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} must be a file only you can read", path.display()),
        ));
    }
    let key = std::fs::read_to_string(path)?.trim().to_owned();
    if key.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the auth key file is empty",
        ));
    }
    Ok(key)
}

/// This process's node (the bridge holds one).
pub struct Node {
    _private: (),
}

/// Starts the node: with the test auth key, or the saved sign-in, or (when
/// `signing_in`) signed out, to sign in. None when there is nothing to
/// start with: no network is touched.
pub fn start(state_root: &Path, signing_in: bool) -> io::Result<Option<Node>> {
    let state = NodeState::at(state_root);
    let (key, blob, ephemeral) = match std::env::var_os(AUTH_KEY_FILE).filter(|v| !v.is_empty()) {
        Some(path) => (Some(read_auth_key(Path::new(&path))?), Vec::new(), true),
        None => match state.load() {
            Saved::Blob(blob) => (None, blob, false),
            Saved::Nothing if signing_in => (None, Vec::new(), false),
            Saved::Nothing => return Ok(None),
            Saved::Unreadable(why) => {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
            }
            Saved::Locked => return Err(crate::transport::keychain_locked()),
        },
    };
    let dir = state_root.join("tailscale");
    ensure_private_dir(&dir)?;
    if !ephemeral {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name("tailnet-save".into())
            .spawn(move || {
                for blob in rx {
                    SAVES.run(|| {
                        if let Err(e) = state.save(&blob) {
                            log(format_args!(
                                "zettyd: could not save the Tailscale sign-in: {e}"
                            ));
                        }
                    });
                }
            })?;
        let _ = SAVER.set(Mutex::new(tx));
    }
    let dir = cstring(&dir.to_string_lossy())?;
    let host = cstring(&crate::transport::device_name(state_root))?;
    let key = key.as_deref().map(cstring).transpose()?;
    let mut blob = blob;
    call(|err| {
        // SAFETY: every pointer outlives the call; the bridge copies them.
        unsafe {
            zt_start(
                dir.as_ptr().cast_mut(),
                host.as_ptr().cast_mut(),
                key.as_ref()
                    .map_or(std::ptr::null_mut(), |k| k.as_ptr().cast_mut()),
                c_int::from(ephemeral),
                if blob.is_empty() {
                    std::ptr::null_mut()
                } else {
                    blob.as_mut_ptr()
                },
                blob.len(),
                Some(on_state),
                if ephemeral { None } else { Some(on_persist) },
                Some(on_log),
                err,
            )
        }
    })?;
    Ok(Some(Node { _private: () }))
}

struct NodeListener(c_int);

impl Listener for NodeListener {
    fn accept(&self) -> io::Result<(UnixStream, String)> {
        let mut remote = [0 as c_char; 128];
        // SAFETY: the bridge writes at most remote.len() bytes, NUL included.
        let fd = unsafe { zt_accept(self.0, remote.as_mut_ptr(), remote.len()) };
        if fd < 0 {
            return Err(io::Error::other("the tailnet listener closed"));
        }
        // SAFETY: a connected descriptor the bridge hands over to us.
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        let addr = unsafe { CStr::from_ptr(remote.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        Ok((stream, addr))
    }
}

impl Transport for Node {
    fn me(&self) -> io::Result<PeerNode> {
        self.status()?.me.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotConnected, "not signed in to Tailscale")
        })
    }

    fn listen(&self, port: u16) -> io::Result<Box<dyn Listener>> {
        // SAFETY: err is ours to read.
        let id = call(|err| unsafe { zt_listen(port, err) })?;
        Ok(Box::new(NodeListener(id)))
    }

    fn whois(&self, addr: &str) -> io::Result<Option<PeerNode>> {
        let addr = cstring(addr)?;
        // SAFETY: addr outlives the call.
        let json = take(unsafe { zt_whois_json(addr.as_ptr().cast_mut()) });
        Ok(json.and_then(|j| peers::parse_whois(j.as_bytes())))
    }

    fn dial(&self, addr: &str, port: u16, timeout: Duration) -> io::Result<UnixStream> {
        let ip = cstring(addr)?;
        let ms = c_int::try_from(timeout.as_millis()).unwrap_or(c_int::MAX);
        // SAFETY: ip outlives the call.
        let fd = call(|err| unsafe { zt_dial(ip.as_ptr().cast_mut(), port, ms, err) })?;
        // SAFETY: a connected descriptor the bridge hands over to us.
        Ok(unsafe { UnixStream::from_raw_fd(fd) })
    }

    fn path(&self, addr: &str, timeout: Duration) -> io::Result<LinkPath> {
        let ip = cstring(addr)?;
        let ms = c_int::try_from(timeout.as_millis()).unwrap_or(c_int::MAX);
        // SAFETY: ip outlives the call.
        let json = take(unsafe { zt_ping_json(ip.as_ptr().cast_mut(), ms) })
            .ok_or_else(|| io::Error::other("Tailscale did not answer the ping"))?;
        peers::parse_ping(json.as_bytes()).map_err(io::Error::other)
    }

    fn status(&self) -> io::Result<Status> {
        // SAFETY: no arguments.
        let json = take(unsafe { zt_status_json() })
            .ok_or_else(|| io::Error::other("Tailscale did not answer"))?;
        peers::parse_status(json.as_bytes()).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Tailscale's status is unreadable",
            )
        })
    }

    fn info(&self) -> TailnetInfo {
        let event = EVENT
            .lock()
            .ok()
            .and_then(|e| e.clone())
            .unwrap_or_default();
        let mut info = match self.status() {
            Ok(status) => info_from(&status),
            Err(_) => TailnetInfo {
                state: if event.state.is_empty() {
                    "Starting".into()
                } else {
                    event.state.clone()
                },
                ..TailnetInfo::default()
            },
        };
        if info.state == TailnetInfo::NEEDS_LOGIN {
            info.auth_url = event.auth_url;
            info.name = None;
            info.address = None;
        }
        info.error = event.error;
        info
    }

    fn login(&self) -> io::Result<TailnetInfo> {
        // Signed in already, or waiting on the tailnet's admin: no page to
        // open either way.
        let now = self.info();
        if now.state == TailnetInfo::RUNNING || now.state == TailnetInfo::NEEDS_MACHINE_AUTH {
            return Ok(now);
        }
        if let Ok(mut last) = EVENT.lock()
            && let Some(e) = last.as_mut()
        {
            e.browse = false;
        }
        // SAFETY: err is ours to read.
        call(|err| unsafe { zt_login(err) })?;
        let deadline = Instant::now() + LOGIN_WAIT;
        let mut last = EVENT
            .lock()
            .map_err(|_| io::Error::other("a poisoned lock"))?;
        loop {
            if let Some(e) = last.as_ref()
                && ((e.browse && e.auth_url.is_some())
                    || e.state == TailnetInfo::RUNNING
                    || e.state == TailnetInfo::NEEDS_MACHINE_AUTH)
            {
                break;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Tailscale sent no sign-in page",
                ));
            }
            last = EVENT_CHANGED
                .wait_timeout(last, left)
                .map_err(|_| io::Error::other("a poisoned lock"))?
                .0;
        }
        let page = last.as_ref().and_then(|e| e.auth_url.clone());
        drop(last);
        let mut info = self.info();
        if info.state != TailnetInfo::RUNNING && info.state != TailnetInfo::NEEDS_MACHINE_AUTH {
            info.state = TailnetInfo::NEEDS_LOGIN.into();
            info.auth_url = page;
        }
        Ok(info)
    }

    fn rename(&self, name: &str) -> io::Result<()> {
        let name = cstring(name)?;
        // SAFETY: the bridge copies the name before returning.
        call(|err| unsafe { zt_set_hostname(name.as_ptr().cast_mut(), err) }).map(|_| ())
    }

    fn logout(&self) -> io::Result<()> {
        // SAFETY: err is ours to read.
        call(|err| unsafe { zt_logout(err) }).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<OsString, OsString> {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    #[test]
    fn holders_keep_the_users_own_tuning_but_never_the_nodes_values() {
        // A server started from an older Zetty pane: the app's node values
        // came with it, beside one the user set.
        let inherited = env(&[
            ("TS_NETSTACK_KEEPALIVE_IDLE", "1m"),
            ("TS_NETSTACK_KEEPALIVE_INTERVAL", "3s"),
            ("TS_NO_LOGS_NO_SUPPORT", "true"),
            ("HOME", "/Users/me"),
        ]);
        let aside: HashMap<_, _> = inherited_tuning(&inherited).into_iter().collect();
        let get = |k: &str| aside.get(&OsString::from(k)).cloned();
        assert_eq!(
            get("TS_NETSTACK_KEEPALIVE_IDLE"),
            None,
            "the user's own passes on"
        );
        assert_eq!(get("TS_NETSTACK_KEEPALIVE_INTERVAL"), Some(None));
        assert_eq!(get("TS_NO_LOGS_NO_SUPPORT"), Some(None));
        assert_eq!(get("HOME"), None);
        assert!(inherited_tuning(&env(&[("HOME", "/Users/me")])).is_empty());
    }
}
