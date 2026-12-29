//! A blocking connection to the supervisor or to a holder: the hello
//! exchange, then frames. Used by the supervisor to reach its holders, by
//! the command line, and by the app's client library (`zetty-client`),
//! which is why it lives here rather than in zettyd.

use std::io::{self, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::{
    ErrorCode, Frame, HOLDERS, Msg, PROTOCOL, ProtoError, SUPPORTED, read_frame, write_frame,
};

/// How long a reply may take before a request gives up, by default.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Conn {
    stream: UnixStream,
    /// The protocol version both sides agreed on.
    pub version: u16,
}

/// Writes to a socket whose peer may have gone as an error (EPIPE), never
/// SIGPIPE: the client library runs in an app that may not ignore the
/// signal, as a Rust program does. Apple sockets carry it as an option
/// (`no_sigpipe`, set at every hello); Linux says it on each send.
pub struct Quiet<'a>(pub &'a UnixStream);

impl Write for Quiet<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: a live socket and `buf.len()` readable bytes.
            let n = unsafe {
                libc::send(
                    self.0.as_raw_fd(),
                    buf.as_ptr().cast(),
                    buf.len(),
                    libc::MSG_NOSIGNAL,
                )
            };
            if n < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(n as usize)
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            (&mut &*self.0).write(buf)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Marks `stream` so a write after its peer went fails without SIGPIPE
/// (Apple; elsewhere `Quiet` does it per send). Std sets it on sockets it
/// connects, not on a pair (the ssh relay's).
pub fn no_sigpipe(stream: &UnixStream) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        use std::os::fd::AsRawFd;
        let on: libc::c_int = 1;
        // SAFETY: a live socket and an int option of its own size.
        let r = unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&on as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(target_vendor = "apple"))]
    let _ = stream;
    Ok(())
}

fn io_err(e: ProtoError) -> io::Error {
    match e {
        ProtoError::Io(e) => e,
        other => io::Error::new(ErrorKind::InvalidData, other.to_string()),
    }
}

/// The other side speaks no protocol version this one does: `theirs` is
/// what it does speak.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionMismatch {
    pub theirs: std::ops::RangeInclusive<u16>,
}

impl VersionMismatch {
    /// Whether the other side is the older one.
    pub fn they_are_older(&self) -> bool {
        self.theirs.end() < SUPPORTED.start()
    }

    /// From the side that connected, naming the other as `them` and this
    /// side as `us`: which machine to update.
    pub fn advice(&self, them: &str, us: &str, where_they_are: &str) -> String {
        let (a, b) = (self.theirs.start(), self.theirs.end());
        let (c, d) = (SUPPORTED.start(), SUPPORTED.end());
        if self.they_are_older() {
            format!(
                "{them} {where_they_are} speaks protocol {a}..={b}, older than this {us} ({c}..={d}): update {them} {where_they_are}"
            )
        } else {
            format!(
                "{them} {where_they_are} speaks protocol {a}..={b}, newer than this {us} ({c}..={d}): update {us} on this machine"
            )
        }
    }
}

/// On its own, with no names for either side (`advice` has them).
impl std::fmt::Display for VersionMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (a, b) = (self.theirs.start(), self.theirs.end());
        let (c, d) = (SUPPORTED.start(), SUPPORTED.end());
        let (than, update) = if self.they_are_older() {
            ("older", "the other end")
        } else {
            ("newer", "this one")
        };
        write!(
            f,
            "the other end speaks protocol {a}..={b}, {than} than this one ({c}..={d}): update {update}"
        )
    }
}

impl std::error::Error for VersionMismatch {}

/// Connects to `path`, refusing a socket another user serves: the server's
/// default folder is under `/tmp`, where anyone may have made it first.
fn own_socket(path: &Path, timeout: Duration) -> io::Result<UnixStream> {
    let stream = connect_within(path, timeout)?;
    // SAFETY: getuid cannot fail.
    crate::local::check_own_peer(&stream, unsafe { libc::getuid() })?;
    Ok(stream)
}

/// A connect that waits at most `timeout` for a place in the server's queue.
/// One that has stopped accepting (a holder stopped with SIGSTOP) fills it
/// with the connections its callers gave up on, and on Linux a plain
/// connect then waits for room for ever; Linux bounds that wait by the
/// socket's send timeout, set before connecting. macOS refuses at once.
fn connect_within(path: &Path, timeout: Duration) -> io::Result<UnixStream> {
    use std::os::fd::{FromRawFd, OwnedFd};
    // SAFETY: a zeroed sockaddr_un is valid; the path is copied in bounds.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} cannot be a socket path", path.display()),
        ));
    }
    addr.sun_family = libc::AF_UNIX as _;
    for (to, b) in addr.sun_path.iter_mut().zip(bytes) {
        *to = *b as _;
    }
    // SAFETY: plain socket calls on a descriptor this function owns.
    unsafe {
        // Close-on-exec from the start where the system allows it, as std's
        // own connect: a holder spawned meanwhile on another thread must not
        // inherit it (macOS spawns with POSIX_SPAWN_CLOEXEC_DEFAULT).
        #[cfg(target_os = "linux")]
        let kind = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let kind = libc::SOCK_STREAM;
        let fd = libc::socket(libc::AF_UNIX, kind, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(fd);
        let raw = std::os::fd::AsRawFd::as_raw_fd(&fd);
        if libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC) != 0 {
            return Err(io::Error::last_os_error());
        }
        if !timeout.is_zero() {
            let tv = libc::timeval {
                tv_sec: timeout.as_secs().min(i32::MAX as u64) as _,
                tv_usec: timeout
                    .subsec_micros()
                    .max(u32::from(timeout.as_secs() == 0)) as _,
            };
            if libc::setsockopt(
                raw,
                libc::SOL_SOCKET,
                libc::SO_SNDTIMEO,
                (&raw const tv).cast(),
                std::mem::size_of::<libc::timeval>() as _,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let len = std::mem::size_of::<libc::sa_family_t>() + bytes.len() + 1;
        if libc::connect(raw, (&raw const addr).cast(), len as _) != 0 {
            let e = io::Error::last_os_error();
            return Err(if e.kind() == io::ErrorKind::WouldBlock {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "no place in its queue in time: it is not accepting",
                )
            } else {
                e
            });
        }
        Ok(UnixStream::from(fd))
    }
}

impl Conn {
    /// Connects and says hello. A refusal is an error carrying its reason.
    pub fn connect(path: &Path, client: &str) -> io::Result<Conn> {
        Conn::connect_within(path, client, DEFAULT_TIMEOUT)
    }

    /// Like `connect`, with `timeout` for the hello as well as later replies.
    pub fn connect_within(path: &Path, client: &str, timeout: Duration) -> io::Result<Conn> {
        Conn::over(own_socket(path, timeout)?, client, timeout)
    }

    /// Connects to a holder: offers every version a holder may still
    /// speak (`HOLDERS`), not only this build's window.
    pub fn to_holder(path: &Path, client: &str, timeout: Duration) -> io::Result<Conn> {
        Conn::greet(own_socket(path, timeout)?, client, timeout, &HOLDERS)
    }

    /// Says hello to a holder over a stream already open (a joined one).
    pub fn over_to_holder(stream: UnixStream, client: &str, timeout: Duration) -> io::Result<Conn> {
        Conn::greet(stream, client, timeout, &HOLDERS)
    }

    /// Says hello over a stream already open: a dialled connection, whose
    /// next peer is another server.
    pub fn over(stream: UnixStream, client: &str, timeout: Duration) -> io::Result<Conn> {
        Conn::greet(stream, client, timeout, &SUPPORTED)
    }

    fn greet(
        stream: UnixStream,
        client: &str,
        timeout: Duration,
        offer: &std::ops::RangeInclusive<u16>,
    ) -> io::Result<Conn> {
        no_sigpipe(&stream)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let mut conn = Conn {
            stream,
            version: PROTOCOL,
        };
        conn.send(&Frame::Control(Msg::Hello {
            min: *offer.start(),
            max: *offer.end(),
            client: client.to_owned(),
        }))?;
        match conn.recv()? {
            Some(Frame::Control(Msg::Welcome { version, .. })) => {
                conn.version = version;
                Ok(conn)
            }
            Some(Frame::Control(Msg::Refuse { min, max, .. })) => Err(io::Error::new(
                ErrorKind::Unsupported,
                VersionMismatch { theirs: min..=max },
            )),
            // A server that turns the connection away says why (a tailnet
            // peer it does not admit).
            Some(Frame::Control(Msg::Error { code, message })) => Err(io::Error::new(
                if code == ErrorCode::Refused {
                    ErrorKind::PermissionDenied
                } else {
                    ErrorKind::Other
                },
                message,
            )),
            Some(other) => Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("expected a welcome, got {other:?}"),
            )),
            None => Err(io::Error::new(
                ErrorKind::UnexpectedEof,
                "closed during hello",
            )),
        }
    }

    /// `None` waits forever.
    pub fn set_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(timeout)
    }

    pub fn send(&mut self, frame: &Frame) -> io::Result<()> {
        write_frame(&mut Quiet(&self.stream), frame)
    }

    /// The next frame; `None` once the other side has closed.
    pub fn recv(&mut self) -> io::Result<Option<Frame>> {
        read_frame(&mut self.stream).map_err(io_err)
    }

    /// Sends `msg` and returns the next control message, skipping output.
    pub fn request(&mut self, msg: Msg) -> io::Result<Msg> {
        self.send(&Frame::Control(msg))?;
        self.next_control()
    }

    /// The next control message, skipping output: the rest of an answer
    /// that comes in several (a move's progress, then its end).
    pub fn next_control(&mut self) -> io::Result<Msg> {
        loop {
            match self.recv()? {
                Some(Frame::Control(m)) => return Ok(m),
                Some(_) => {}
                None => {
                    return Err(io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "closed before replying",
                    ));
                }
            }
        }
    }

    pub fn stream(&self) -> &UnixStream {
        &self.stream
    }

    /// The stream, for a protocol that follows this one (after `Joined`).
    pub fn into_stream(self) -> UnixStream {
        self.stream
    }
}

/// The exit code of an `ssh` whose connection failed. It gets `within` to
/// end on its own first: the remote's status (`zettyd relay`'s 3 for no
/// server there) reaches ssh a moment after its output ends, and killing it
/// before then loses that status to the signal.
pub fn ssh_exit_code(ssh: &mut std::process::Child, within: Duration) -> Option<i32> {
    let deadline = std::time::Instant::now() + within;
    loop {
        match ssh.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => break,
        }
    }
    let _ = ssh.kill();
    ssh.wait().ok().and_then(|s| s.code())
}

/// How long a failed ssh is given to say how it ended.
pub const SSH_EXIT_WAIT: Duration = Duration::from_secs(2);

/// What `ssh <host>` runs there to reach that machine's server, as one
/// argument: the login shell reads it with `-c`, whatever shell it is. It
/// adds `~/.local/bin`, where `install.sh` links zettyd, to the PATH (a
/// command over SSH gets a non-login shell, and Ubuntu's adds that folder
/// only at login). Only `sh` sees the PATH change: csh reads `$PATH:` as a
/// variable modifier, and in single quotes sh, bash, zsh, fish and csh all
/// pass it on untouched.
pub const SSH_RELAY: &str =
    "sh -c 'PATH=\"$PATH:$HOME/.local/bin\"; export PATH; exec zettyd relay'";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mismatch_on_its_own_reads_as_a_sentence() {
        let older = VersionMismatch { theirs: 0..=0 }.to_string();
        let newer = VersionMismatch {
            theirs: SUPPORTED.end() + 1..=SUPPORTED.end() + 2,
        }
        .to_string();
        for text in [&older, &newer] {
            assert!(text.starts_with("the other end speaks protocol "), "{text}");
            assert!(!text.contains("there") && !text.contains("  "), "{text}");
        }
        let ours = format!("({}..={})", SUPPORTED.start(), SUPPORTED.end());
        assert!(
            older.ends_with(&format!("older than this one {ours}: update the other end")),
            "{older}"
        );
        assert!(
            newer.ends_with(&format!("newer than this one {ours}: update this one")),
            "{newer}"
        );
    }
}
