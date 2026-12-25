//! Pushed streams: a server's workspace changes (`zc_subscribe`) and a pane
//! session's screen (`zc_attach`). Each has its own reader thread, which is
//! the only thread that calls the stream's callback.

use std::ffi::{c_char, c_void};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, ThreadId};
use std::time::Duration;

use zetty_proto::client::Conn;
use zetty_proto::{Frame, Msg, read_frame};

use crate::{ErrorSlot, arg, open};

/// Called on the stream's own thread: `kind` 0 is a control message as
/// JSON, 1 output bytes, 2 the end (why, possibly empty; always the last).
pub type ZcOnEvent =
    Option<unsafe extern "C" fn(ctx: *mut c_void, kind: u8, bytes: *const u8, len: usize)>;

const CONTROL: u8 = 0;
const OUTPUT: u8 = 1;
const END: u8 = 2;

/// How long the hello and the first reply may take.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

/// The caller's callback and context, carried to the reader thread.
struct Sink {
    on: unsafe extern "C" fn(*mut c_void, u8, *const u8, usize),
    ctx: *mut c_void,
}

// SAFETY: the caller hands the context to the library's thread; the header
// says callbacks run there.
unsafe impl Send for Sink {}

impl Sink {
    fn emit(&self, kind: u8, bytes: &[u8]) {
        // SAFETY: the caller's callback, with its own context.
        unsafe { (self.on)(self.ctx, kind, bytes.as_ptr(), bytes.len()) }
    }
}

/// A subscription or an attached session.
pub struct ZcStream {
    /// Input and resizes go here; after the end, nothing more is written.
    writer: Mutex<Conn>,
    /// An attached session takes input and resizes; a subscription does not.
    takes_input: bool,
    /// The same socket, shut down from outside the writer's lock, so an
    /// interrupt or a close never waits behind a stalled write.
    socket: UnixStream,
    /// Set by `zc_stream_close`: the reader delivers nothing after it.
    closed: Arc<AtomicBool>,
    /// Set by the reader once it delivered the end.
    ended: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    reader_id: ThreadId,
}

/// Starts the reader over `conn`: `first` (the reply that opened the
/// stream) is delivered first, then every frame until the end.
fn start(conn: Conn, first: Msg, sink: Sink, takes_input: bool) -> Result<*mut ZcStream, String> {
    conn.set_timeout(None).map_err(|e| e.to_string())?;
    let mut reader = conn.stream().try_clone().map_err(|e| e.to_string())?;
    let socket = conn.stream().try_clone().map_err(|e| e.to_string())?;
    let closed = Arc::new(AtomicBool::new(false));
    let ended = Arc::new(AtomicBool::new(false));
    let (c, e) = (closed.clone(), ended.clone());
    let handle = std::thread::Builder::new()
        .name("zetty-client stream".into())
        .spawn(move || {
            let live = || !c.load(Ordering::SeqCst);
            // A message that cannot be encoded ends the stream, rather
            // than reach the caller as an empty one.
            let encoded = |m: &Msg| {
                serde_json::to_vec(m).map_err(|e| format!("a message could not be encoded: {e}"))
            };
            let why: String = 'read: {
                match encoded(&first) {
                    Ok(json) if live() => sink.emit(CONTROL, &json),
                    Ok(_) => {}
                    Err(e) => break 'read e,
                }
                loop {
                    match read_frame(&mut reader) {
                        Ok(Some(Frame::Output(bytes))) if live() => sink.emit(OUTPUT, &bytes),
                        Ok(Some(Frame::Control(m))) if live() => {
                            match encoded(&m) {
                                Ok(json) => sink.emit(CONTROL, &json),
                                Err(e) => break 'read e,
                            }
                            if matches!(m, Msg::Exited { .. }) {
                                break 'read "the session ended".into();
                            }
                        }
                        Ok(Some(_)) if live() => {}
                        Ok(None) => break 'read "the server closed the connection".into(),
                        Err(err) => break 'read format!("the connection failed: {err}"),
                        // Closed by the caller: stop without a word.
                        Ok(Some(_)) => return,
                    }
                }
            };
            e.store(true, Ordering::SeqCst);
            if live() {
                sink.emit(END, why.as_bytes());
            }
        })
        .map_err(|e| e.to_string())?;
    let reader_id = handle.thread().id();
    Ok(Box::into_raw(Box::new(ZcStream {
        writer: Mutex::new(conn),
        takes_input,
        socket,
        closed,
        ended,
        reader: Some(handle),
        reader_id,
    })))
}

fn sink(on: ZcOnEvent, ctx: *mut c_void) -> Result<Sink, String> {
    on.map(|on| Sink { on, ctx })
        .ok_or_else(|| "no callback given".to_owned())
}

/// The server's workspace: the current `WorkspaceChanged` first, then
/// every change, through `on` on the stream's own thread.
///
/// # Safety
/// `socket` and `client` are NULL or NUL-terminated; `ctx` stays valid
/// until `zc_stream_close` returns; `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_subscribe(
    socket: *const c_char,
    client: *const c_char,
    on: ZcOnEvent,
    ctx: *mut c_void,
    error: *mut *mut c_char,
) -> *mut ZcStream {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let opened = (|| {
        let socket = unsafe { arg(socket, "socket path") }?;
        let client = unsafe { arg(client, "client name") }?;
        let sink = sink(on, ctx)?;
        let mut conn = open(socket, client)?;
        match conn.request(Msg::Subscribe).map_err(|e| e.to_string())? {
            first @ Msg::WorkspaceChanged { .. } => start(conn, first, sink, false),
            Msg::Error { message, .. } => Err(message),
            other => Err(format!("unexpected reply: {other:?}")),
        }
    })();
    opened.unwrap_or_else(|why| error.fail(&why))
}

/// Attaches to the pane session `session` of the server at `socket`, at
/// `cols` x `rows`: through the server to find its holder, then to the
/// holder directly (a server restart does not cut it). `Attached` comes
/// first, then the screen as output; `Exited` then the end. `shown`: the
/// view is on screen (`zc_stream_visibility`).
///
/// # Safety
/// As `zc_subscribe`; `session` is NULL or NUL-terminated.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn zc_attach(
    socket: *const c_char,
    client: *const c_char,
    session: *const c_char,
    cols: u16,
    rows: u16,
    shown: bool,
    on: ZcOnEvent,
    ctx: *mut c_void,
    error: *mut *mut c_char,
) -> *mut ZcStream {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let opened = (|| {
        let socket = unsafe { arg(socket, "socket path") }?;
        let client = unsafe { arg(client, "client name") }?;
        let session = unsafe { arg(session, "session name") }?;
        let sink = sink(on, ctx)?;
        let holder = match open(socket, client)?
            .request(Msg::Resolve {
                name: session.to_owned(),
            })
            .map_err(|e| e.to_string())?
        {
            Msg::Resolved { socket } => socket,
            Msg::Error { message, .. } => return Err(format!("{session}: {message}")),
            other => return Err(format!("unexpected reply: {other:?}")),
        };
        let mut conn = Conn::to_holder(Path::new(&holder), client, OPEN_TIMEOUT)
            .map_err(|e| format!("cannot reach {session}'s holder: {e}"))?;
        match conn
            .request(Msg::Attach { cols, rows, shown })
            .map_err(|e| e.to_string())?
        {
            first @ Msg::Attached { .. } => start(conn, first, sink, true),
            Msg::Error { message, .. } => Err(format!("{session}: {message}")),
            other => Err(format!("unexpected reply: {other:?}")),
        }
    })();
    opened.unwrap_or_else(|why| error.fail(&why))
}

/// The holder of session `session` of the server at `socket`: its socket
/// is `holders/<session>.sock` beside the server's, so reaching it needs no
/// call to zettyd (which may be restarting, or off). A name that is not a
/// session's cannot leave that folder.
pub(crate) fn holder(
    socket: &str,
    client: &str,
    session: &str,
    timeout: Duration,
) -> Result<Conn, String> {
    if !zetty_proto::valid_name(session) {
        return Err(format!("not a session name: {session:?}"));
    }
    let holders = Path::new(socket)
        .parent()
        .unwrap_or(Path::new("."))
        .join("holders");
    let path = zetty_proto::local::socket_path(&holders, session);
    let conn = Conn::to_holder(&path, client, timeout).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
            format!("{session}: no such session")
        }
        _ => format!("cannot reach {session}'s holder: {e}"),
    })?;
    conn.set_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    Ok(conn)
}

/// Types `len` bytes into the pane session `session` of the server at
/// `socket` without attaching: one `Input` to its holder directly
/// (`holders/<session>.sock`), so it works while zettyd restarts. The
/// session keeps its size and whoever is attached sees the result.
/// `timeout_ms` bounds the connect and the write (0: the library's
/// default). False with `*error` set on failure.
///
/// # Safety
/// As `zc_attach`; `bytes` points at `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_send(
    socket: *const c_char,
    client: *const c_char,
    session: *const c_char,
    bytes: *const u8,
    len: usize,
    timeout_ms: u32,
    error: *mut *mut c_char,
) -> bool {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let sent = (|| {
        let socket = unsafe { arg(socket, "socket path") }?;
        let client = unsafe { arg(client, "client name") }?;
        let session = unsafe { arg(session, "session name") }?;
        if bytes.is_null() && len > 0 {
            return Err("no bytes given".to_owned());
        }
        // SAFETY: the caller passes `len` readable bytes.
        let data = if len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec()
        };
        let timeout = match timeout_ms {
            0 => OPEN_TIMEOUT,
            ms => Duration::from_millis(u64::from(ms)),
        };
        let mut conn = holder(socket, client, session, timeout)?;
        conn.send(&Frame::Input(data))
            .map_err(|e| format!("cannot type into {session}: {e}"))
    })();
    match sent {
        Ok(()) => true,
        Err(why) => {
            let _: *mut u8 = error.fail(&why);
            false
        }
    }
}

/// Ends the pane session `session` of the server at `socket` through its
/// holder directly (`holders/<session>.sock`): the holder hangs up its
/// program and, after a grace, kills it. Needs no zettyd, so a pane closed
/// while the server is off or restarting still ends. `timeout_ms` bounds
/// the connect and the write (0: the library's default). False with
/// `*error` set on failure.
///
/// # Safety
/// As `zc_send`, without the bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_kill(
    socket: *const c_char,
    client: *const c_char,
    session: *const c_char,
    timeout_ms: u32,
    error: *mut *mut c_char,
) -> bool {
    // SAFETY (here and below): the arguments are as this function's contract says.
    let error = unsafe { ErrorSlot::new(error) };
    let killed = (|| {
        let socket = unsafe { arg(socket, "socket path") }?;
        let client = unsafe { arg(client, "client name") }?;
        let session = unsafe { arg(session, "session name") }?;
        let timeout = match timeout_ms {
            0 => OPEN_TIMEOUT,
            ms => Duration::from_millis(u64::from(ms)),
        };
        holder(socket, client, session, timeout)?
            .send(&Frame::Control(Msg::Kill))
            .map_err(|e| format!("cannot end {session}: {e}"))
    })();
    match killed {
        Ok(()) => true,
        Err(why) => {
            let _: *mut u8 = error.fail(&why);
            false
        }
    }
}

/// # Safety
/// `stream` is NULL or live.
unsafe fn write(stream: *mut ZcStream, frame: Frame) -> bool {
    if stream.is_null() {
        return false;
    }
    // SAFETY: this function's contract.
    let stream = unsafe { &*stream };
    if !stream.takes_input
        || stream.ended.load(Ordering::SeqCst)
        || stream.closed.load(Ordering::SeqCst)
    {
        return false;
    }
    let mut w = stream.writer.lock().unwrap_or_else(|e| e.into_inner());
    if w.send(&frame).is_ok() {
        return true;
    }
    // A write that failed (its 10 s timeout, say) may have sent part of
    // the frame, and the next one would start inside it: the holder would
    // type headers and resizes into the program. End the stream instead, as
    // the app link does; the reader then delivers the end.
    let _ = stream.socket.shutdown(Shutdown::Both);
    false
}

/// Types `len` bytes into an attached session. False once it has ended,
/// for a subscription, or for a NULL stream; a write that fails ends the
/// stream (part of the frame may have gone) and delivers the end.
///
/// # Safety
/// `stream` is NULL or live; `bytes` points at `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_stream_input(
    stream: *mut ZcStream,
    bytes: *const u8,
    len: usize,
) -> bool {
    if bytes.is_null() && len > 0 {
        return false;
    }
    let data = if len == 0 {
        Vec::new()
    } else {
        // SAFETY: the caller passes `len` readable bytes.
        unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec()
    };
    // SAFETY: this function's contract.
    unsafe { write(stream, Frame::Input(data)) }
}

/// Resizes an attached session. False as `zc_stream_input`.
///
/// # Safety
/// `stream` is NULL or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_stream_resize(stream: *mut ZcStream, cols: u16, rows: u16) -> bool {
    // SAFETY: this function's contract.
    unsafe { write(stream, Frame::Control(Msg::Resize { cols, rows })) }
}

/// Tells an attached session's holder whether the view is on screen: the
/// session is sized to the smallest view shown. Only for a holder whose
/// `attached` said `shared` (an older one answers with an error event,
/// which ends nothing). False as `zc_stream_input`.
///
/// # Safety
/// `stream` is NULL or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_stream_visibility(stream: *mut ZcStream, shown: bool) -> bool {
    // SAFETY: this function's contract.
    unsafe { write(stream, Frame::Control(Msg::Visibility { shown })) }
}

/// Ends a stream. Once it returns, its callback never runs again; called
/// from inside that callback, it returns at once and that call is the
/// last. NULL is ignored.
///
/// # Safety
/// `stream` is NULL or live, closed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_stream_close(stream: *mut ZcStream) {
    if stream.is_null() {
        return;
    }
    // SAFETY: from Box::into_raw in start, closed once.
    let mut stream = unsafe { Box::from_raw(stream) };
    stream.closed.store(true, Ordering::SeqCst);
    let _ = stream.socket.shutdown(Shutdown::Both);
    if let Some(reader) = stream.reader.take()
        && std::thread::current().id() != stream.reader_id
    {
        let _ = reader.join();
    }
}

/// Stops a stream without freeing it: a `zc_stream_input` blocked in
/// another thread returns false at once, later input fails, and no end
/// (kind 2) follows; a callback already running may finish. Safe while
/// other threads use the stream; never blocks. False for NULL.
///
/// # Safety
/// `stream` is NULL or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zc_stream_interrupt(stream: *mut ZcStream) -> bool {
    if stream.is_null() {
        return false;
    }
    // SAFETY: a live handle from zc_subscribe or zc_attach.
    let stream = unsafe { &*stream };
    stream.closed.store(true, Ordering::SeqCst);
    let _ = stream.socket.shutdown(Shutdown::Both);
    true
}
