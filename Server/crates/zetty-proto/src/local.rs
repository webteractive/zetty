//! How the supervisor and its holders find each other on one machine: file
//! names in the holders directory, the socket path limit, and the rule that
//! the directories are private to their user.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// The longest socket path `bind` accepts: `sun_path` is 104 bytes on macOS
/// and 108 on Linux, one of them the terminating NUL.
#[cfg(target_os = "macos")]
pub const SOCKET_PATH_MAX: usize = 103;
#[cfg(not(target_os = "macos"))]
pub const SOCKET_PATH_MAX: usize = 107;

pub fn socket_path(holders: &Path, name: &str) -> PathBuf {
    holders.join(format!("{name}.sock"))
}

pub fn meta_path(holders: &Path, name: &str) -> PathBuf {
    holders.join(format!("{name}.json"))
}

/// The file a holder keeps locked (`flock`) for as long as it runs.
pub fn lock_path(holders: &Path, name: &str) -> PathBuf {
    holders.join(format!("{name}.lock"))
}

/// Whether the holder of `name` still runs: its lock is held. Unlike a
/// connect, this holds for a holder that is stopped or not accepting, whose
/// full queue refuses connections as a missing listener does, and unlike a
/// pid it cannot be mistaken for another process. False for a holder of a
/// build that keeps no lock.
pub fn holder_running(holders: &Path, name: &str) -> bool {
    let Ok(file) = fs::File::open(lock_path(holders, name)) else {
        return false;
    };
    // SAFETY: flock on a descriptor of ours, released as it closes.
    let held = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0;
    held && io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock
}

/// An error unless `path` fits in a socket address.
pub fn check_socket_path(path: &Path) -> io::Result<()> {
    let len = path.as_os_str().len();
    if len > SOCKET_PATH_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "socket path is {len} bytes, over the {SOCKET_PATH_MAX} this system allows: {}",
                path.display()
            ),
        ));
    }
    Ok(())
}

/// Creates `dir` 0700, or makes sure an existing one is the user's own and
/// shut to everyone else: anyone who can write there can take a session over.
/// One that is ours and only readable by others is tightened to 0700; one
/// that others can write to, or that is not ours, is refused untouched.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match DirBuilder::new().recursive(true).mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let md = fs::symlink_metadata(dir)?;
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let refuse = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} must be a directory owned by you that no one else can write to",
                dir.display()
            ),
        )
    };
    if !md.is_dir() || md.uid() != uid || md.mode() & 0o022 != 0 {
        return Err(refuse());
    }
    if md.mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The uid of the process on the other end of a Unix socket.
#[cfg(target_os = "macos")]
pub fn peer_uid(s: &UnixStream) -> Option<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: getpeereid writes two ids for a connected Unix socket.
    let ok = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) };
    (ok == 0).then_some(uid)
}

/// The uid of the process on the other end of a Unix socket.
#[cfg(target_os = "linux")]
pub fn peer_uid(s: &UnixStream) -> Option<u32> {
    // SAFETY: an all-zero ucred is a valid value to be overwritten.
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

/// An error unless the socket's other end runs as `uid`. A server or
/// holder socket can sit in a folder others can write to (`/tmp`); one
/// served by another user would read every keystroke sent to it.
pub fn check_own_peer(s: &UnixStream, uid: u32) -> io::Result<()> {
    match peer_uid(s) {
        Some(peer) if peer == uid => Ok(()),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the socket is served by another user; not connecting",
        )),
        None => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cannot tell who serves the socket; not connecting",
        )),
    }
}

#[cfg(test)]
mod peer_tests {
    use super::*;

    #[test]
    fn a_socket_pair_is_served_by_us() {
        let (a, _b) = UnixStream::pair().unwrap();
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        assert_eq!(peer_uid(&a), Some(me));
        check_own_peer(&a, me).unwrap();
    }

    /// Anyone can bind a socket in a shared folder such as /tmp: a server
    /// run by another user must be refused before a keystroke reaches it.
    #[test]
    fn a_server_of_another_user_is_refused() {
        let (a, _b) = UnixStream::pair().unwrap();
        // SAFETY: getuid cannot fail.
        let other = unsafe { libc::getuid() } + 1;
        let e = check_own_peer(&a, other).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("another user"), "{e}");
    }
}
