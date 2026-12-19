//! `zettyd relay`: an SSH session's way in. `ssh <host> zettyd relay`
//! copies its stdin to this machine's server socket and the socket to its
//! stdout, so a client elsewhere speaks the protocol unchanged and no port
//! is opened. The SSH login is the identity: the relay goes only to a
//! socket, in a directory, that belong to the user it runs as, served by a
//! process of that user.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::Path;

use crate::dirs::ServerDirs;

/// Exit codes, as the CLI's: 1 refused, 3 no server.
pub const EXIT_REFUSED: u8 = 1;
pub const EXIT_NO_SERVER: u8 = 3;

pub struct RelayError {
    pub code: u8,
    pub message: String,
}

fn refused(message: String) -> RelayError {
    RelayError {
        code: EXIT_REFUSED,
        message,
    }
}

fn not_running() -> RelayError {
    RelayError {
        code: EXIT_NO_SERVER,
        message: format!("zettyd is not running on {}", host_name()),
    }
}

fn host_name() -> String {
    nix_host_name().unwrap_or_else(|| "this machine".into())
}

fn nix_host_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most the buffer's length.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    let end = buf.iter().position(|&b| b == 0)?;
    (ok == 0 && end > 0).then(|| String::from_utf8_lossy(&buf[..end]).into_owned())
}

fn uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

/// The directory and socket must be the user's own: no link, no one else's,
/// no directory others can write to (where a socket could be swapped).
fn check(dir: &Path, socket: &Path) -> Result<(), RelayError> {
    let me = uid();
    let d = match std::fs::symlink_metadata(dir) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(not_running()),
        Err(e) => return Err(refused(format!("cannot read {}: {e}", dir.display()))),
    };
    if !d.is_dir() || d.uid() != me || d.mode() & 0o022 != 0 {
        return Err(refused(format!(
            "{} is not a private directory of yours; not relaying",
            dir.display()
        )));
    }
    let s = match std::fs::symlink_metadata(socket) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(not_running()),
        Err(e) => return Err(refused(format!("cannot read {}: {e}", socket.display()))),
    };
    if !s.file_type().is_socket() || s.uid() != me {
        return Err(refused(format!(
            "{} is not your own server's socket; not relaying",
            socket.display()
        )));
    }
    Ok(())
}

/// Connects to this machine's server, checked, for a relay.
pub fn connect() -> Result<UnixStream, RelayError> {
    let dirs = ServerDirs::locate().map_err(|e| refused(e.to_string()))?;
    check(&dirs.root, &dirs.socket)?;
    let stream = match UnixStream::connect(&dirs.socket) {
        Ok(s) => s,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(not_running());
        }
        Err(e) => {
            return Err(refused(format!(
                "cannot reach {}: {e}",
                dirs.socket.display()
            )));
        }
    };
    if peer_uid(&stream) != Some(uid()) {
        return Err(refused(format!(
            "{} is served by another user; not relaying",
            dirs.socket.display()
        )));
    }
    Ok(stream)
}

#[cfg(target_os = "macos")]
fn peer_uid(s: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: getpeereid writes two ids for a connected Unix socket.
    let ok = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) };
    (ok == 0).then_some(uid)
}

#[cfg(target_os = "linux")]
fn peer_uid(s: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED writes at most `len` bytes into cred.
    let ok = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (ok == 0).then_some(cred.uid)
}

/// Copies stdin to the server and the server to stdout until the server
/// closes; stdin's end is passed on as the end of the client's requests.
pub fn run() -> Result<(), RelayError> {
    let mut stream = connect()?;
    // The server learns the connection is relayed (it may not dial on).
    zetty_proto::write_frame(
        &mut stream,
        &zetty_proto::Frame::Control(zetty_proto::Msg::Relayed),
    )
    .map_err(|e| refused(format!("cannot reach the server: {e}")))?;
    let mut to_server = stream.try_clone().map_err(|e| refused(e.to_string()))?;
    let upstream = std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let _ = io::copy(&mut stdin, &mut to_server);
        let _ = to_server.shutdown(Shutdown::Write);
    });
    let mut from_server = stream;
    let mut stdout = io::stdout().lock();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match from_server.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if stdout
                    .write_all(&buf[..n])
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    break;
                }
            }
        }
    }
    // The server is done: stdin may still be open (an idle client); the
    // process ends anyway.
    drop(upstream);
    Ok(())
}
