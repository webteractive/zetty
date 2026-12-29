//! The app's side of the server's app link (`AttachApp`): the window verbs
//! any client asks this server for arrive here as `AppCall`s, and the app
//! answers each with `AppReply`. One connection of its own: it takes no
//! other request once attached.

use std::ffi::c_char;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

use zetty_proto::client::{Conn, Quiet};
use zetty_proto::{Frame, Msg, write_frame};

use crate::{ErrorSlot, arg, c_string, open};

/// How long a reply may take to go out: a server that stopped reading
/// must not hold the app's call thread for good.
const REPLY_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// An attached app link. `next` and `reply` may run on different threads.
pub struct ZcAppLink {
    reader: Mutex<Conn>,
    writer: Mutex<UnixStream>,
    /// The same socket, shut down from any thread (`zc_app_link_interrupt`).
    socket: UnixStream,
}

/// Attaches to the server at `socket` as this machine's app. NULL with
/// `*error` when the server is not there or another app is attached.
///
/// # Safety
/// `socket` and `client` are NULL or NUL-terminated; `error` is NULL or
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_app_link_open(
    socket: *const c_char,
    client: *const c_char,
    error: *mut *mut c_char,
) -> *mut ZcAppLink {
    // SAFETY: the caller's contract, passed on; no token.
    unsafe { zc_app_link_open_owner(socket, client, std::ptr::null(), error) }
}

/// `zc_app_link_open`, first claiming `token` (`Claim`) on the link: what
/// the server keeps for that client (the app's scratch panes) lives while
/// the link is open and ends a grace period after it closes. A NULL
/// `token` claims nothing.
///
/// # Safety
/// `socket`, `client` and `token` are NULL or NUL-terminated; `error` is
/// NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_app_link_open_owner(
    socket: *const c_char,
    client: *const c_char,
    token: *const c_char,
    error: *mut *mut c_char,
) -> *mut ZcAppLink {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let token = if token.is_null() {
        Ok(None)
    } else {
        unsafe { arg(token, "owner token") }.map(Some)
    };
    let made = token.and_then(|token| {
        let (s, c) = unsafe { arg(socket, "socket path") }
            .and_then(|s| Ok((s, unsafe { arg(client, "client name") }?)))?;
        let mut conn = open(s, c)?;
        conn.set_timeout(Some(std::time::Duration::from_secs(10)))
            .map_err(|e| e.to_string())?;
        if let Some(token) = token {
            match conn.request(Msg::Claim {
                token: token.to_owned(),
            }) {
                Ok(Msg::Claimed) => {}
                Ok(Msg::Error { message, .. }) => return Err(message),
                Ok(other) => return Err(format!("unexpected reply: {other:?}")),
                Err(e) => return Err(format!("no reply: {e}")),
            }
        }
        match conn.request(Msg::AttachApp) {
            Ok(Msg::AppAttached) => {}
            Ok(Msg::Error { message, .. }) => return Err(message),
            Ok(other) => return Err(format!("unexpected reply: {other:?}")),
            Err(e) => return Err(format!("no reply: {e}")),
        }
        // Calls come whenever someone asks: wait for them for good.
        // Replies do not (`Bounded`).
        conn.set_timeout(None).map_err(|e| e.to_string())?;
        let writer = conn.stream().try_clone().map_err(|e| e.to_string())?;
        let socket = conn.stream().try_clone().map_err(|e| e.to_string())?;
        Ok(ZcAppLink {
            reader: Mutex::new(conn),
            writer: Mutex::new(writer),
            socket,
        })
    });
    match made {
        Ok(link) => Box::into_raw(Box::new(link)),
        Err(why) => error.fail(&why),
    }
}

/// Blocks for the next call and returns it as JSON (`{"type":"app_call",
/// "id","verb","args","origin"}`), or the next Other Macs caller
/// (`{"type":"app_incoming","id","address","peer"}`, taken with
/// `zc_take_incoming`). NULL with `*error` once the link has
/// ended: the server went away, or `zc_app_link_interrupt`.
///
/// # Safety
/// `link` is NULL or from `zc_app_link_open` and not closed; `error` is NULL
/// or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_app_link_next(
    link: *mut ZcAppLink,
    error: *mut *mut c_char,
) -> *mut c_char {
    // SAFETY: this function's contract.
    let error = unsafe { ErrorSlot::new(error) };
    if link.is_null() {
        return error.fail("no link given");
    }
    // SAFETY: a live handle from zc_app_link_open.
    let link = unsafe { &*link };
    let mut conn = link.reader.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        match conn.recv() {
            Ok(Some(Frame::Control(call @ (Msg::AppCall { .. } | Msg::AppIncoming { .. })))) => {
                return match serde_json::to_string(&call) {
                    Ok(json) => c_string(&json),
                    Err(e) => error.fail(&e.to_string()),
                };
            }
            Ok(Some(_)) => {}
            Ok(None) => return error.fail("the server closed the link"),
            Err(e) => return error.fail(&format!("the link ended: {e}")),
        }
    }
}

/// Answers call `id`: what the verb printed, or with `error_text` (NULL for
/// none) why it failed and `status` the app's exit status (0 for none; 2,
/// a usage error, reaches the caller as one). False once the link has
/// ended, or when the reply could not go out within 5 s (the server
/// stopped reading): the link is ended then, as a frame cut short would
/// garble every later one.
///
/// # Safety
/// `link` is NULL or from `zc_app_link_open` and not closed; `output` and
/// `error_text` are NULL or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_app_link_reply(
    link: *mut ZcAppLink,
    id: u64,
    output: *const c_char,
    error_text: *const c_char,
    status: i32,
) -> bool {
    if link.is_null() {
        return false;
    }
    // SAFETY: a live handle from zc_app_link_open.
    let link = unsafe { &*link };
    let output = if output.is_null() {
        ""
    } else {
        // SAFETY: this function's contract.
        unsafe { arg(output, "output") }.unwrap_or("")
    };
    let error = if error_text.is_null() {
        None
    } else {
        // SAFETY: this function's contract.
        unsafe { arg(error_text, "error") }.ok().map(str::to_owned)
    };
    let frame = Frame::Control(Msg::AppReply {
        id,
        output: output.to_owned(),
        error,
        status: (status != 0).then_some(status),
    });
    let writer = link.writer.lock().unwrap_or_else(|e| e.into_inner());
    let mut bounded = Bounded {
        stream: &writer,
        until: std::time::Instant::now() + REPLY_WRITE_TIMEOUT,
    };
    let sent = write_frame(&mut bounded, &frame).is_ok();
    if !sent {
        let _ = link.socket.shutdown(Shutdown::Both);
    }
    sent
}

/// Writes within one deadline for the whole frame: the socket's own write
/// timeout starts again after every partial write.
struct Bounded<'a> {
    stream: &'a UnixStream,
    until: std::time::Instant,
}

impl std::io::Write for Bounded<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let left = self
            .until
            .checked_duration_since(std::time::Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or(std::io::ErrorKind::TimedOut)?;
        self.stream.set_write_timeout(Some(left))?;
        Quiet(self.stream).write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Ends the link without freeing it: a `zc_app_link_next` blocked in
/// another thread returns NULL at once. Never blocks. False for NULL.
///
/// # Safety
/// `link` is NULL or from `zc_app_link_open` and not closed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_app_link_interrupt(link: *mut ZcAppLink) -> bool {
    if link.is_null() {
        return false;
    }
    // SAFETY: a live handle from zc_app_link_open.
    let _ = unsafe { &*link }.socket.shutdown(Shutdown::Both);
    true
}

/// Closes the link (the server fails any call it had not answered). NULL
/// is ignored. Call once nothing is inside `zc_app_link_next`.
///
/// # Safety
/// `link` is NULL or from `zc_app_link_open`, closed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_app_link_close(link: *mut ZcAppLink) {
    if !link.is_null() {
        // SAFETY: from Box::into_raw in zc_app_link_open, closed once.
        let link = unsafe { Box::from_raw(link) };
        let _ = link.socket.shutdown(Shutdown::Both);
    }
}
