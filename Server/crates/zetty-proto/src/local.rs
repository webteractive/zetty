//! How the supervisor and its holders find each other on one machine: file
//! names in the holders directory, the socket path limit, and the rule that
//! the directories are private to their user.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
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
