//! The Zetty app's client library for zettyd, behind a C ABI
//! (`include/zetty_client.h` is the contract).
//!
//! Messages cross as the protocol's own JSON (`zetty_proto::Msg`), so the C
//! surface stays small and a new message needs no new function. Every call
//! that talks to a server blocks: the app makes them off its main thread.
//! Strings the library returns are freed with `zc_string_free`; a NULL
//! handle or string is an error, never a crash.

#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::{CStr, CString, c_char};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use zetty_proto::Msg;
use zetty_proto::client::Conn;

mod app_link;
mod core;
mod stream;
pub use app_link::*;
pub use core::*;
pub use stream::*;

/// How long a request waits for its reply unless `zc_set_timeout` says
/// otherwise: past the server's own wait for the app (60 s).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(65);
/// The least a peer's `Dial` is given: past zettyd's own dial timeout.
const DIAL_WAIT: Duration = Duration::from_secs(15);
/// How long ssh may take to connect; the hello over ssh waits this long
/// on top of its own timeout.
const SSH_CONNECT_SECS: u64 = 10;

/// A connection to one server. Calls on it are serialized. Replies carry
/// no request id, so once a request fails part-way (a timeout, an
/// interrupt) a late reply could answer the next one: the connection is
/// then dead, and every later call says to reconnect.
pub struct ZcConn {
    conn: Mutex<Conn>,
    /// The same socket, shut down from outside the lock (`zc_conn_interrupt`).
    socket: UnixStream,
    dead: AtomicBool,
    /// The reply timeout in milliseconds (0: none), for the error's words.
    timeout_ms: AtomicU64,
    /// The ssh carrying it (`zc_connect_ssh`), ended with the connection.
    ssh: Option<Child>,
}

impl Drop for ZcConn {
    fn drop(&mut self) {
        if let Some(ssh) = self.ssh.as_mut() {
            let _ = ssh.kill();
            let _ = ssh.wait();
        }
    }
}

impl ZcConn {
    fn kill(&self) {
        self.dead.store(true, Ordering::SeqCst);
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

const LOST: &str = "the connection was lost; reconnect";

/// A string for C: NULs (which C cannot carry) become spaces.
pub(crate) fn c_string(s: &str) -> *mut c_char {
    CString::new(s.replace('\0', " "))
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

/// The caller's `char **error` slot, where a failure's words go.
#[derive(Clone, Copy)]
pub(crate) struct ErrorSlot(*mut *mut c_char);

impl ErrorSlot {
    /// # Safety
    /// `slot` is NULL or writable for as long as this is used.
    pub(crate) unsafe fn new(slot: *mut *mut c_char) -> ErrorSlot {
        ErrorSlot(slot)
    }

    /// Stores `why` (when the caller gave a slot) and returns NULL.
    pub(crate) fn fail<T>(self, why: &str) -> *mut T {
        if !self.0.is_null() {
            // SAFETY: `new`'s contract: NULL or writable.
            unsafe { *self.0 = c_string(why) };
        }
        std::ptr::null_mut()
    }
}

/// A C string argument as UTF-8; `what` names it in the error.
///
/// # Safety
/// `p` is NULL or NUL-terminated, and outlives `'a`.
pub(crate) unsafe fn arg<'a>(p: *const c_char, what: &str) -> Result<&'a str, String> {
    if p.is_null() {
        return Err(format!("no {what} given"));
    }
    // SAFETY: this function's contract.
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .map_err(|_| format!("the {what} is not UTF-8"))
}

/// A connection to the server at `socket`, saying it is `client`.
pub(crate) fn open(socket: &str, client: &str) -> Result<Conn, String> {
    Conn::connect(Path::new(socket), client).map_err(|e| format!("cannot reach {socket}: {e}"))
}

/// Connects to the server listening at `socket` (its `zettyd.sock`),
/// naming this client `client`. NULL on failure, with `*error` set when
/// `error` is not NULL.
///
/// # Safety
/// `socket` and `client` are NULL or NUL-terminated; `error` is NULL or
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_connect(
    socket: *const c_char,
    client: *const c_char,
    error: *mut *mut c_char,
) -> *mut ZcConn {
    // SAFETY: this function's contract is connect_with's.
    unsafe { connect_with(socket, client, None, std::ptr::null_mut(), error) }
}

/// `zc_connect` bounded by `timeout_ms`: the hello and, until
/// `zc_set_timeout` says otherwise, every request (0: the defaults). When
/// the server refuses the hello for its protocol, `*theirs` (if not NULL)
/// is the newest version it speaks, else it is left alone.
///
/// # Safety
/// As `zc_connect`; `theirs` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_connect_within(
    socket: *const c_char,
    client: *const c_char,
    timeout_ms: u32,
    theirs: *mut u16,
    error: *mut *mut c_char,
) -> *mut ZcConn {
    let within = (timeout_ms > 0).then(|| Duration::from_millis(u64::from(timeout_ms)));
    // SAFETY: this function's contract is connect_with's.
    unsafe { connect_with(socket, client, within, theirs, error) }
}

/// # Safety
/// As `zc_connect_within`.
unsafe fn connect_with(
    socket: *const c_char,
    client: *const c_char,
    within: Option<Duration>,
    theirs: *mut u16,
    error: *mut *mut c_char,
) -> *mut ZcConn {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let timeout = within.unwrap_or(REQUEST_TIMEOUT);
    let opened = unsafe { arg(socket, "socket path") }
        .and_then(|s| Ok((s, unsafe { arg(client, "client name") }?)))
        .and_then(|(s, c)| {
            // The defaults too say which protocol a refusing server speaks.
            let hello = within.unwrap_or(zetty_proto::client::DEFAULT_TIMEOUT);
            Conn::connect_within(Path::new(s), c, hello).map_err(|e| {
                if let (Some(newest), false) = (newest_of(&e), theirs.is_null()) {
                    // SAFETY: the caller passes a writable slot or NULL.
                    unsafe { *theirs = newest };
                }
                format!("cannot reach {s}: {e}")
            })
        });
    match opened.and_then(|conn| handle(conn, timeout)) {
        Ok(conn) => Box::into_raw(Box::new(conn)),
        Err(why) => error.fail(&why),
    }
}

fn handle(conn: Conn, timeout: Duration) -> Result<ZcConn, String> {
    conn.set_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let socket = conn.stream().try_clone().map_err(|e| e.to_string())?;
    Ok(ZcConn {
        conn: Mutex::new(conn),
        socket,
        dead: AtomicBool::new(false),
        timeout_ms: AtomicU64::new(timeout.as_millis() as u64),
        ssh: None,
    })
}

/// Says hello over `stream` to the server `whom` names; a server on
/// another protocol is `(advice, Some(newest it speaks))`.
fn hello(
    stream: UnixStream,
    client: &str,
    timeout: Duration,
    whom: &str,
) -> Result<Conn, (String, Option<u16>)> {
    Conn::over(stream, client, timeout).map_err(|e| {
        match e
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<zetty_proto::client::VersionMismatch>())
        {
            Some(m) => (
                m.advice("zettyd", "Zetty", &format!("on {whom}")),
                Some(*m.theirs.end()),
            ),
            None => (format!("cannot reach {whom}: {e}"), None),
        }
    })
}

/// The newest protocol a server that refused the hello speaks.
fn newest_of(e: &std::io::Error) -> Option<u16> {
    e.get_ref()
        .and_then(|inner| inner.downcast_ref::<zetty_proto::client::VersionMismatch>())
        .map(|m| *m.theirs.end())
}

/// Whether `host` may follow ssh's `--`: a name or `user@name`, never an
/// option, nothing a shell reads specially (the app's relay line for it
/// runs through one). The app's `SSHServerHost.isValid` is the same rule.
fn is_ssh_host(host: &str) -> bool {
    let mut chars = host.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        && host.len() <= 255
        && chars.all(|c| c.is_ascii_alphanumeric() || "._@-".contains(c))
}

/// `zc_connect_ssh` with the ssh to run (tests run a stand-in).
#[doc(hidden)]
pub fn connect_ssh_with(
    program: &Path,
    host: &str,
    client: &str,
    timeout: Duration,
) -> Result<ZcConn, (String, Option<u16>)> {
    if !is_ssh_host(host) {
        return Err((format!("not an ssh host: {host:?}"), None));
    }
    let whom = format!("ssh:{host}");
    let unreachable = |why: String| (format!("cannot reach {whom}: {why}"), None);
    let (mine, theirs) = UnixStream::pair().map_err(|e| unreachable(e.to_string()))?;
    let theirs_out = theirs.try_clone().map_err(|e| unreachable(e.to_string()))?;
    // BatchMode: a poll never waits on a password or host-key question;
    // such a host is unreachable until ssh can log in by itself. The
    // remote PATH reaches where install.sh puts zettyd, as zetty-rs does.
    let mut ssh = Command::new(program)
        .args(["-T", "-o", "BatchMode=yes", "-o"])
        .arg(format!("ConnectTimeout={SSH_CONNECT_SECS}"))
        .args(["--", host, zetty_proto::client::SSH_RELAY])
        .stdin(Stdio::from(OwnedFd::from(theirs)))
        .stdout(Stdio::from(OwnedFd::from(theirs_out)))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| unreachable(format!("cannot run ssh: {e}")))?;
    // The hello waits out the login too: ssh's connect, the remote shell
    // and `zettyd relay` starting all come before the server's hello.
    let login = timeout + Duration::from_secs(SSH_CONNECT_SECS);
    let conn = match hello(mine, client, login, &whom) {
        Ok(conn) => conn,
        Err(mismatch @ (_, Some(_))) => {
            let _ = ssh.kill();
            let _ = ssh.wait();
            return Err(mismatch);
        }
        Err((why, None)) => {
            // `hello` already named the host.
            return Err(
                match zetty_proto::client::ssh_exit_code(
                    &mut ssh,
                    zetty_proto::client::SSH_EXIT_WAIT,
                ) {
                    Some(3) => unreachable("zettyd is not running there".to_owned()),
                    Some(255) => unreachable("ssh could not connect".to_owned()),
                    _ => (why, None),
                },
            );
        }
    };
    let mut handle = match handle(conn, timeout) {
        Ok(handle) => handle,
        Err(why) => {
            // Nothing else owns the ssh yet: end it and reap it here.
            let _ = ssh.kill();
            let _ = ssh.wait();
            return Err(unreachable(why));
        }
    };
    handle.ssh = Some(ssh);
    Ok(handle)
}

/// Another server on the tailnet (`peer`: a name or address from `Peers`),
/// through the one at `socket`: it dials the peer (`Dial`, only peers it
/// admits), then this client says hello to the peer over the same
/// connection, as `zetty-rs --server <peer>` does. `timeout_ms` bounds the
/// hello and each request (0: the defaults); the dial gets at least 15 s,
/// past the server's own. NULL with `*error` naming the peer when it cannot
/// be reached; when it speaks another protocol, `*theirs` (if not NULL) is
/// the newest version it speaks, else it is left alone.
///
/// # Safety
/// `socket`, `client` and `peer` are NULL or NUL-terminated; `theirs` and
/// `error` are NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_connect_peer(
    socket: *const c_char,
    client: *const c_char,
    peer: *const c_char,
    timeout_ms: u32,
    theirs: *mut u16,
    error: *mut *mut c_char,
) -> *mut ZcConn {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let timeout = if timeout_ms > 0 {
        Duration::from_millis(u64::from(timeout_ms))
    } else {
        REQUEST_TIMEOUT
    };
    let made = (|| {
        let socket = unsafe { arg(socket, "socket path") }?;
        let client = unsafe { arg(client, "client name") }?;
        let peer = unsafe { arg(peer, "peer") }?;
        let mut conn = Conn::connect_within(Path::new(socket), client, timeout)
            .map_err(|e| format!("cannot reach {socket}: {e}"))?;
        // The server's own dial may take its DIAL_TIMEOUT (10 s): a shorter
        // bound would call a slow but healthy peer unreachable.
        conn.set_timeout(Some(timeout.max(DIAL_WAIT)))
            .map_err(|e| e.to_string())?;
        match conn.request(Msg::Dial {
            peer: peer.to_owned(),
            app: false,
        }) {
            Ok(Msg::Dialed) => {}
            Ok(Msg::Error { message, .. }) => {
                return Err(format!("cannot reach {peer}: {message}"));
            }
            Ok(other) => return Err(format!("cannot reach {peer}: unexpected reply {other:?}")),
            Err(e) => return Err(format!("cannot reach {peer}: {e}")),
        }
        let conn = hello(conn.into_stream(), client, timeout, peer).map_err(|(why, newest)| {
            if let (Some(newest), false) = (newest, theirs.is_null()) {
                // SAFETY: the caller passes a writable slot or NULL.
                unsafe { *theirs = newest };
            }
            why
        })?;
        handle(conn, timeout)
    })();
    match made {
        Ok(conn) => Box::into_raw(Box::new(conn)),
        Err(why) => error.fail(&why),
    }
}

/// Another Mac's app (`peer`: a name or address from `Peers`), through the
/// server at `socket`: it dials the peer's Other Macs port (`Dial` with
/// `app`, only peers it admits) and hands over the connection, which then
/// speaks the app's protocol: its descriptor, owned by the caller of this
/// function from now on. `timeout_ms` bounds the dial (0: the default; at
/// least the server's own). -1 with `*error` naming the peer when it
/// cannot be reached.
///
/// # Safety
/// `socket`, `client` and `peer` are NULL or NUL-terminated; `error` is
/// NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_dial_app(
    socket: *const c_char,
    client: *const c_char,
    peer: *const c_char,
    timeout_ms: u32,
    error: *mut *mut c_char,
) -> i32 {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let timeout = if timeout_ms > 0 {
        Duration::from_millis(u64::from(timeout_ms))
    } else {
        REQUEST_TIMEOUT
    };
    let made = (|| {
        let socket = unsafe { arg(socket, "socket path") }?;
        let client = unsafe { arg(client, "client name") }?;
        let peer = unsafe { arg(peer, "peer") }?;
        let mut conn = Conn::connect_within(Path::new(socket), client, timeout)
            .map_err(|e| format!("cannot reach {socket}: {e}"))?;
        conn.set_timeout(Some(timeout.max(DIAL_WAIT)))
            .map_err(|e| e.to_string())?;
        match conn.request(Msg::Dial {
            peer: peer.to_owned(),
            app: true,
        }) {
            Ok(Msg::Dialed) => {}
            Ok(Msg::Error { message, .. }) => {
                return Err(format!("cannot reach {peer}: {message}"));
            }
            Ok(other) => return Err(format!("cannot reach {peer}: unexpected reply {other:?}")),
            Err(e) => return Err(format!("cannot reach {peer}: {e}")),
        }
        let stream = conn.into_stream();
        stream.set_read_timeout(None).map_err(|e| e.to_string())?;
        stream.set_write_timeout(None).map_err(|e| e.to_string())?;
        Ok(std::os::fd::IntoRawFd::into_raw_fd(stream))
    })();
    match made {
        Ok(fd) => fd,
        Err(why) => {
            error.fail::<std::ffi::c_void>(&why);
            -1
        }
    }
}

/// Other Macs caller `id` (from an `app_incoming` frame on the app link),
/// taken from the server at `socket` over a new connection that then
/// carries the caller's bytes both ways: its descriptor, owned by the
/// caller of this function from now on. -1 with `*error` saying why (the
/// caller already taken, gone, or waited past the server's window).
///
/// # Safety
/// `socket` and `client` are NULL or NUL-terminated; `error` is NULL or
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_take_incoming(
    socket: *const c_char,
    client: *const c_char,
    id: u64,
    error: *mut *mut c_char,
) -> i32 {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let made = (|| {
        let socket = unsafe { arg(socket, "socket path") }?;
        let client = unsafe { arg(client, "client name") }?;
        let mut conn = Conn::connect_within(Path::new(socket), client, REQUEST_TIMEOUT)
            .map_err(|e| format!("cannot reach {socket}: {e}"))?;
        match conn.request(Msg::TakeIncoming { id }) {
            Ok(Msg::Taken) => {}
            Ok(Msg::Error { message, .. }) => return Err(message),
            Ok(other) => return Err(format!("unexpected reply {other:?}")),
            Err(e) => return Err(e.to_string()),
        }
        let stream = conn.into_stream();
        stream.set_read_timeout(None).map_err(|e| e.to_string())?;
        stream.set_write_timeout(None).map_err(|e| e.to_string())?;
        Ok(std::os::fd::IntoRawFd::into_raw_fd(stream))
    })();
    match made {
        Ok(fd) => fd,
        Err(why) => {
            error.fail::<std::ffi::c_void>(&why);
            -1
        }
    }
}

/// A server reached over SSH: runs `ssh -T -o BatchMode=yes -- <host> …
/// zettyd relay` (as `zetty-rs --server ssh:<host>` does, but never
/// prompting) and says hello through it; the connection owns that ssh and
/// ends it on `zc_close`. `host` is a name or `user@name` ssh resolves with
/// the user's own config. `timeout_ms` bounds each request (0: the
/// defaults), and the hello with 10 s more for ssh to connect and log in.
/// NULL with `*error` naming the host when it cannot be
/// reached; when it speaks another protocol, `*theirs` (if not NULL) is the
/// newest version it speaks, else it is left alone.
///
/// # Safety
/// `host` and `client` are NULL or NUL-terminated; `theirs` and `error`
/// are NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_connect_ssh(
    host: *const c_char,
    client: *const c_char,
    timeout_ms: u32,
    theirs: *mut u16,
    error: *mut *mut c_char,
) -> *mut ZcConn {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let timeout = if timeout_ms > 0 {
        Duration::from_millis(u64::from(timeout_ms))
    } else {
        REQUEST_TIMEOUT
    };
    let made = unsafe { arg(host, "ssh host") }
        .and_then(|host| Ok((host, unsafe { arg(client, "client name") }?)))
        .map_err(|why| (why, None))
        .and_then(|(host, client)| connect_ssh_with(Path::new("ssh"), host, client, timeout));
    match made {
        Ok(conn) => Box::into_raw(Box::new(conn)),
        Err((why, newest)) => {
            if let (Some(newest), false) = (newest, theirs.is_null()) {
                // SAFETY: the caller passes a writable slot or NULL.
                unsafe { *theirs = newest };
            }
            error.fail(&why)
        }
    }
}

/// Sends one message (`msg_json`, a `Msg` as JSON) and returns the reply as
/// JSON. An error reply from the server is a reply; NULL (with `*error`) is
/// for what never got one: bad JSON or an unknown type (never sent), a lost
/// connection, a timeout. Blocks.
///
/// # Safety
/// `conn` is NULL or from `zc_connect` and not closed; `msg_json` is NULL
/// or NUL-terminated; `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_request(
    conn: *mut ZcConn,
    msg_json: *const c_char,
    error: *mut *mut c_char,
) -> *mut c_char {
    // SAFETY: this function's contract.
    let error = unsafe { ErrorSlot::new(error) };
    if conn.is_null() {
        return error.fail("no connection given");
    }
    // SAFETY: a live handle from zc_connect.
    let conn = unsafe { &*conn };
    // SAFETY: this function's contract.
    let msg = match unsafe { arg(msg_json, "message") } {
        Ok(text) => match serde_json::from_str::<Msg>(text) {
            // Any type serde does not know reads as `Unknown`, which the
            // server answers as from a newer client; here it is the
            // caller's mistake, so it is not sent.
            Ok(Msg::Unknown) => {
                let named = serde_json::from_str::<serde_json::Value>(text)
                    .ok()
                    .and_then(|v| v.get("type").map(|t| t.to_string()))
                    .unwrap_or_else(|| "none".to_owned());
                return error.fail(&format!("not a message: unknown type {named}"));
            }
            Ok(msg) => msg,
            Err(e) => return error.fail(&format!("not a message: {e}")),
        },
        Err(why) => return error.fail(&why),
    };
    let mut c = conn.conn.lock().unwrap_or_else(|e| e.into_inner());
    if conn.dead.load(Ordering::SeqCst) {
        return error.fail(LOST);
    }
    answered(conn, c.request(msg), error)
}

/// The next message on `conn` after a `zc_request` whose answer comes in
/// several (a move's `move_progress`, then `move_sent`), as JSON. NULL
/// (with `*error`) for a lost connection, a timeout (`zc_set_timeout`
/// bounds each wait) or an interrupt, after which the connection is dead.
/// Blocks.
///
/// # Safety
/// `conn` is NULL or from `zc_connect` and not closed; `error` is NULL or
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_next(conn: *mut ZcConn, error: *mut *mut c_char) -> *mut c_char {
    // SAFETY: this function's contract.
    let error = unsafe { ErrorSlot::new(error) };
    if conn.is_null() {
        return error.fail("no connection given");
    }
    // SAFETY: a live handle from zc_connect.
    let conn = unsafe { &*conn };
    let mut c = conn.conn.lock().unwrap_or_else(|e| e.into_inner());
    if conn.dead.load(Ordering::SeqCst) {
        return error.fail(LOST);
    }
    answered(conn, c.next_control(), error)
}

/// A reply as JSON, or why none came (the connection is then dead).
fn answered(conn: &ZcConn, reply: std::io::Result<Msg>, error: ErrorSlot) -> *mut c_char {
    match reply {
        Ok(reply) => match serde_json::to_string(&reply) {
            Ok(json) => c_string(&json),
            Err(e) => error.fail(&e.to_string()),
        },
        Err(e) => {
            let interrupted = conn.dead.load(Ordering::SeqCst);
            conn.kill();
            let why = match e.kind() {
                _ if interrupted => "interrupted".to_owned(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                    let ms = conn.timeout_ms.load(Ordering::SeqCst);
                    format!("timed out after {:.1} s", ms as f64 / 1000.0)
                }
                _ => format!("no reply: {e}"),
            };
            error.fail(&format!("{why}; {LOST}"))
        }
    }
}

/// How long `zc_request` waits for a reply: `millis`, or 0 for no limit.
/// False for a NULL or dead connection.
///
/// # Safety
/// `conn` is NULL or from `zc_connect` and not closed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_set_timeout(conn: *mut ZcConn, millis: u64) -> bool {
    if conn.is_null() {
        return false;
    }
    // SAFETY: a live handle from zc_connect.
    let conn = unsafe { &*conn };
    let limit = (millis > 0).then(|| Duration::from_millis(millis));
    let c = conn.conn.lock().unwrap_or_else(|e| e.into_inner());
    if conn.dead.load(Ordering::SeqCst) {
        return false;
    }
    conn.timeout_ms.store(millis, Ordering::SeqCst);
    c.set_timeout(limit).is_ok()
}

/// Ends the connection without freeing it: a `zc_request` blocked on it
/// in another thread returns NULL at once, and every later call says to
/// reconnect. Safe while another thread is inside `zc_request`; never
/// blocks. False for NULL.
///
/// # Safety
/// `conn` is NULL or from `zc_connect` and not closed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_conn_interrupt(conn: *mut ZcConn) -> bool {
    if conn.is_null() {
        return false;
    }
    // SAFETY: a live handle from zc_connect.
    unsafe { &*conn }.kill();
    true
}

/// Closes a connection. NULL is ignored.
///
/// # Safety
/// `conn` is NULL or from `zc_connect`, closed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_close(conn: *mut ZcConn) {
    if !conn.is_null() {
        // SAFETY: from Box::into_raw in zc_connect, closed once.
        drop(unsafe { Box::from_raw(conn) });
    }
}

/// The protocol versions this library speaks, and its build:
/// `{"min":…,"max":…,"version":"…"}`.
#[unsafe(no_mangle)]
pub extern "C" fn zc_protocol() -> *mut c_char {
    c_string(
        &serde_json::json!({
            "min": zetty_proto::SUPPORTED.start(),
            "max": zetty_proto::SUPPORTED.end(),
            "version": zetty_proto::VERSION,
        })
        .to_string(),
    )
}

/// Frees a string the library returned. NULL is ignored.
///
/// # Safety
/// `s` is NULL or a string this library returned, freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_string_free(s: *mut c_char) {
    if !s.is_null() {
        // SAFETY: from CString::into_raw in c_string, freed once.
        drop(unsafe { CString::from_raw(s) });
    }
}
